//! Captura de tela no macOS com o ScreenCaptureKit (macOS 12.3 ou mais novo).
//!
//! A lista vem do `SCShareableContent` (monitores e janelas, menos as do próprio Stream). Cada
//! captura é um `SCStream` que entrega os quadros em BGRA numa fila do GCD; o encoder recebe o
//! `CVPixelBuffer` (memória do IOSurface, sem cópia) e a prévia recebe uma cópia reduzida em RGBA.
//! O tempo dos quadros é o relógio do sistema (host time), o mesmo dos pacotes de som do
//! ScreenCaptureKit, em unidades de 100 ns.
//!
//! "Esconder o Stream da captura": o filtro do monitor deixa o próprio app de fora, e a janela
//! do Stream é marcada como não compartilhável (`NSWindowSharingNone`) para os outros programas.
//!
//! Na primeira vez o macOS pede permissão de "Gravação de Tela"; sem ela a lista vem com erro.

use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchRetained};
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{AllocAnyThread, DefinedClass, MainThreadMarker, define_class, msg_send};
use objc2_app_kit::{
    NSBitmapFormat, NSBitmapImageRep, NSRunningApplication, NSScreen, NSView, NSWindowSharingType,
};
use objc2_core_foundation::{CFArray, CFDictionary, CFNumber, CFString, CFType};
use objc2_core_graphics::{
    CGDirectDisplayID, CGDisplayCopyDisplayMode, CGDisplayMode, CGMainDisplayID,
};
use objc2_core_media::{CMSampleBuffer, CMTime};
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow,
    CVPixelBufferGetHeight, CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress,
    CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress, kCVPixelFormatType_32BGRA,
};
use objc2_foundation::{NSArray, NSError, NSObject, NSObjectProtocol, NSString};
use objc2_screen_capture_kit::{
    SCContentFilter, SCDisplay, SCFrameStatus, SCRunningApplication, SCShareableContent, SCStream,
    SCStreamConfiguration, SCStreamDelegate, SCStreamFrameInfoStatus, SCStreamOutput,
    SCStreamOutputType, SCWindow,
};

use stream_core::nome_amigavel;

use crate::{
    AoChegarQuadro, AreaDaTela, Borda, ConsumidorGpu, ErroCaptura, Fonte, FonteId, Icone,
    JanelaNaCaptura, Opcoes, Quadro, bgra_para_rgba, tamanho_reduzido,
};

/// A prévia não precisa de mais que isto (economiza processador em 4K a 60 quadros/s).
const INTERVALO_DA_PREVIA: Duration = Duration::from_millis(33);

/// Quanto esperar o sistema responder (lista, começar e parar a captura).
const ESPERA: Duration = Duration::from_secs(5);

/// Opção "Esconder o Stream da captura de tela", lida ao começar cada captura.
static ESCONDER: AtomicBool = AtomicBool::new(true);

/// Um quadro capturado, como o encoder recebe: a imagem BGRA do ScreenCaptureKit.
pub struct QuadroGpu<'a> {
    pub imagem: &'a CVPixelBuffer,
    pub largura: u32,
    pub altura: u32,
    /// Momento da captura no relógio do sistema (host time), em unidades de 100 ns.
    pub tempo_100ns: i64,
}

/// O ScreenCaptureKit existe a partir do macOS 12.3.
pub fn suportado() -> bool {
    objc2::runtime::AnyClass::get(c"SCStream").is_some()
}

/// Texto de um `NSError` do sistema.
pub fn texto_do_erro(erro: Option<&NSError>) -> String {
    erro.map_or_else(
        || "o sistema não respondeu".into(),
        |e| e.localizedDescription().to_string(),
    )
}

const SEM_PERMISSAO: &str = "o macOS não deixou o Stream ver a tela. Abra Ajustes do Sistema → \
     Privacidade e Segurança → Gravação de Tela (ou \"Gravação de Tela e Áudio do Sistema\"), \
     ligue o Stream e abra o Stream de novo";

/// O que pode ser capturado agora (pergunta ao sistema e espera a resposta).
pub fn conteudo() -> Result<Retained<SCShareableContent>, ErroCaptura> {
    conteudo_com(true)
}

/// `so_na_tela`: sem as janelas minimizadas ou de outras mesas.
fn conteudo_com(so_na_tela: bool) -> Result<Retained<SCShareableContent>, ErroCaptura> {
    if !suportado() {
        return Err(ErroCaptura::NaoSuportado);
    }
    let (envia, recebe) = mpsc::sync_channel(1);
    let bloco = RcBlock::new(
        move |conteudo: *mut SCShareableContent, erro: *mut NSError| {
            // SAFETY: o sistema passa um SCShareableContent válido ou nulo; `retain` guarda a nossa
            // própria referência para usar depois que o bloco terminar.
            let conteudo = unsafe { Retained::retain(conteudo) };
            let resultado = conteudo.ok_or_else(|| {
                // SAFETY: quando não nulo, o erro é um NSError válido durante a chamada do bloco.
                let erro = unsafe { erro.as_ref() };
                let codigo = erro.map_or(0, |e| e.code());
                // -3801: a pessoa não deu a permissão de gravação de tela.
                if codigo == -3801 {
                    SEM_PERMISSAO.to_string()
                } else {
                    format!("{} ({SEM_PERMISSAO})", texto_do_erro(erro))
                }
            });
            let _ = envia.send(resultado);
        },
    );
    // SAFETY: o bloco é válido e o sistema guarda uma referência a ele até chamá-lo.
    unsafe {
        SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(
            true, so_na_tela, &bloco,
        );
    }
    match recebe.recv_timeout(ESPERA) {
        Ok(Ok(c)) => Ok(c),
        Ok(Err(e)) => Err(ErroCaptura::Sistema(e)),
        Err(_) => Err(ErroCaptura::Sistema(
            "o macOS não respondeu com a lista de telas".into(),
        )),
    }
}

/// Tamanho do monitor em pixels de verdade (o `SCDisplay` dá em pontos).
fn pixels_do_monitor(id: CGDirectDisplayID) -> Option<(u32, u32)> {
    let modo = CGDisplayCopyDisplayMode(id)?;
    let l = CGDisplayMode::pixel_width(Some(&modo));
    let a = CGDisplayMode::pixel_height(Some(&modo));
    (l > 0 && a > 0).then_some((l as u32, a as u32))
}

/// Pixels por ponto de um monitor (2 nas telas Retina).
fn escala_do_monitor(id: CGDirectDisplayID) -> f64 {
    let Some(modo) = CGDisplayCopyDisplayMode(id) else {
        return 1.0;
    };
    let pontos = CGDisplayMode::width(Some(&modo));
    let pixels = CGDisplayMode::pixel_width(Some(&modo));
    if pontos == 0 {
        1.0
    } else {
        (pixels as f64 / pontos as f64).max(1.0)
    }
}

/// Janelas que valem a pena mostrar: normais (camada 0), com título, de outro app.
fn janela_listavel(janela: &SCWindow) -> bool {
    // SAFETY: leituras simples de propriedades de um SCWindow válido.
    unsafe {
        let frame = janela.frame();
        janela.windowLayer() == 0
            && frame.size.width >= 40.0
            && frame.size.height >= 40.0
            && janela
                .title()
                .is_some_and(|t| !t.to_string().trim().is_empty())
            && janela
                .owningApplication()
                .is_some_and(|a| a.processID() as u32 != std::process::id())
    }
}

pub fn listar_fontes() -> Result<Vec<Fonte>, ErroCaptura> {
    let conteudo = conteudo_com(false)?;
    let principal = CGMainDisplayID();
    let mut fontes = Vec::new();
    // SAFETY: leituras simples de propriedades de objetos válidos do ScreenCaptureKit.
    unsafe {
        let mut monitores = conteudo.displays().to_vec();
        // O principal primeiro.
        monitores.sort_by_key(|d| d.displayID() != principal);
        for (n, monitor) in monitores.iter().enumerate() {
            let id = monitor.displayID();
            let (l, a) =
                pixels_do_monitor(id).unwrap_or((monitor.width() as u32, monitor.height() as u32));
            fontes.push(Fonte::monitor(
                id as isize,
                format!("Monitor {}", n + 1),
                Some((l, a)),
                id == principal,
            ));
        }
        for janela in conteudo.windows().iter() {
            if !janela_listavel(&janela) {
                continue;
            }
            let titulo = janela.title().map(|t| t.to_string()).unwrap_or_default();
            let app = janela
                .owningApplication()
                .map(|a| a.applicationName().to_string())
                .unwrap_or_default();
            fontes.push(Fonte::janela(
                janela.windowID() as isize,
                titulo,
                nome_amigavel(&app),
                !janela.isOnScreen(),
            ));
        }
    }
    Ok(fontes)
}

/// Ícone do aplicativo dono da janela.
pub fn icone(janela: isize) -> Option<Icone> {
    let conteudo = conteudo_com(false).ok()?;
    // SAFETY: leituras simples de propriedades de objetos válidos.
    let pid = unsafe {
        conteudo
            .windows()
            .iter()
            .find(|j| j.windowID() as isize == janela)?
            .owningApplication()?
            .processID()
    };
    let app = NSRunningApplication::runningApplicationWithProcessIdentifier(pid)?;
    let tiff = app.icon()?.TIFFRepresentation()?;
    let versoes = NSBitmapImageRep::imageRepsWithData(&tiff);
    let mut melhor: Option<Icone> = None;
    for versao in versoes.iter() {
        let Ok(versao) = versao.downcast::<NSBitmapImageRep>() else {
            continue;
        };
        let Some(icone) = pixels(&versao) else {
            continue;
        };
        // O menor com pelo menos 48 pixels, ou o maior que houver.
        let melhora = melhor.as_ref().is_none_or(|m| {
            if m.largura < 48 {
                icone.largura > m.largura
            } else {
                icone.largura >= 48 && icone.largura < m.largura
            }
        });
        if melhora {
            melhor = Some(icone);
        }
    }
    melhor
}

/// Copia um bitmap de 8 bits por canal, RGBA intercalado. Outros formatos ficam sem ícone.
fn pixels(imagem: &NSBitmapImageRep) -> Option<Icone> {
    let (l, a) = (imagem.pixelsWide(), imagem.pixelsHigh());
    let linha = imagem.bytesPerRow();
    let formato = imagem.bitmapFormat();
    if !(1..=1024).contains(&l)
        || !(1..=1024).contains(&a)
        || imagem.bitsPerSample() != 8
        || imagem.samplesPerPixel() != 4
        || imagem.isPlanar()
        || formato.contains(NSBitmapFormat::AlphaFirst)
        || linha < l * 4
    {
        return None;
    }
    let (l, a, linha) = (l as usize, a as usize, linha as usize);
    let dados = NonNull::new(imagem.bitmapData())?;
    // SAFETY: o NSBitmapImageRep diz que tem `a` linhas de `linha` bytes a partir de `dados`,
    // que valem enquanto `imagem` existir; copiamos agora.
    let dados = unsafe { std::slice::from_raw_parts(dados.as_ptr(), linha * a) };
    let premultiplicado = !formato.contains(NSBitmapFormat::AlphaNonpremultiplied);
    let mut rgba = Vec::with_capacity(l * a * 4);
    for y in 0..a {
        for p in dados[y * linha..y * linha + l * 4].as_chunks::<4>().0 {
            let alfa = u32::from(p[3]);
            let cor = |c: u8| {
                if premultiplicado && alfa > 0 {
                    (u32::from(c) * 255 / alfa).min(255) as u8
                } else {
                    c
                }
            };
            rgba.extend_from_slice(&[cor(p[0]), cor(p[1]), cor(p[2]), p[3]]);
        }
    }
    Some(Icone {
        largura: l as u32,
        altura: a as u32,
        rgba,
    })
}

/// `janela` é o `NSView` da janela do app (o que o eframe dá como identificador nativo).
pub fn esconder_da_captura(janela: isize, esconder: bool) -> Result<JanelaNaCaptura, ErroCaptura> {
    ESCONDER.store(esconder, Ordering::Relaxed);
    if janela != 0
        && let Some(_mtm) = MainThreadMarker::new()
    {
        // SAFETY: o app passa o ponteiro do NSView da própria janela, que vive enquanto o app
        // está aberto; estamos na thread principal, onde o AppKit pode ser usado.
        let visao = unsafe { (janela as *const NSView).as_ref() };
        if let Some(janela) = visao.and_then(|v| v.window()) {
            janela.setSharingType(if esconder {
                NSWindowSharingType::None
            } else {
                NSWindowSharingType::ReadOnly
            });
        }
    }
    Ok(if esconder {
        JanelaNaCaptura::Escondida
    } else {
        JanelaNaCaptura::Visivel
    })
}

/// No macOS não há a borda amarela do Windows (o sistema mostra o ícone de gravação no menu).
pub fn borda_pode_ser_desligada() -> bool {
    false
}

/// Área útil (sem o menu e o Dock) do monitor com o ponto `(x, y)` em pixels, com a origem no
/// canto de cima à esquerda do monitor principal (como o winit conta).
pub fn area_util_do_monitor(x: i32, y: i32) -> Option<AreaDaTela> {
    let mtm = MainThreadMarker::new()?;
    let telas = NSScreen::screens(mtm);
    let altura_principal = telas.iter().next()?.frame().size.height;
    let mut melhor: Option<(f64, AreaDaTela)> = None;
    for tela in telas.iter() {
        let escala = tela.backingScaleFactor();
        let (px, py) = (f64::from(x) / escala, f64::from(y) / escala);
        // O AppKit conta de baixo para cima; o winit, de cima para baixo.
        let virar = |r: objc2_foundation::NSRect| {
            let topo = altura_principal - (r.origin.y + r.size.height);
            (
                r.origin.x,
                topo,
                r.origin.x + r.size.width,
                topo + r.size.height,
            )
        };
        let (e, t, d, b) = virar(tela.frame());
        let dx = (e - px).max(px - d).max(0.0);
        let dy = (t - py).max(py - b).max(0.0);
        let distancia = dx * dx + dy * dy;
        let (ue, ut, ud, ub) = virar(tela.visibleFrame());
        let area = AreaDaTela {
            esquerda: (ue * escala).round() as i32,
            topo: (ut * escala).round() as i32,
            direita: (ud * escala).round() as i32,
            baixo: (ub * escala).round() as i32,
        };
        if melhor.as_ref().is_none_or(|(m, _)| distancia < *m) {
            melhor = Some((distancia, area));
        }
    }
    melhor.map(|(_, a)| a)
}

/// O que a fila de quadros e a interface dividem.
struct Compartilhado {
    ultimo: Mutex<Option<Quadro>>,
    erro: Mutex<Option<ErroCaptura>>,
    numero: AtomicU64,
    parar: AtomicBool,
}

fn travar<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Entrega cada quadro ao encoder e, de vez em quando, à prévia.
struct Entrega {
    consumidor: Option<Box<dyn ConsumidorGpu>>,
    ao_chegar: AoChegarQuadro,
    lado_maximo: u32,
    ultima_previa: Option<Instant>,
}

pub struct Interno {
    entrega: Mutex<Entrega>,
    compartilhado: Arc<Compartilhado>,
}

define_class!(
    // SAFETY: NSObject não exige nada de uma subclasse, e `Saida` não implementa `Drop`.
    #[unsafe(super(NSObject))]
    #[name = "StreamSaidaDaCapturaDeTela"]
    #[ivars = Arc<Interno>]
    struct Saida;

    // SAFETY: NSObjectProtocol não tem métodos obrigatórios.
    unsafe impl NSObjectProtocol for Saida {}

    // SAFETY: a assinatura do método é a do protocolo SCStreamOutput.
    unsafe impl SCStreamOutput for Saida {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        fn recebeu(&self, _stream: &SCStream, amostra: &CMSampleBuffer, tipo: SCStreamOutputType) {
            if tipo == SCStreamOutputType::Screen {
                self.ivars().quadro(amostra);
            }
        }
    }

    // SAFETY: a assinatura do método é a do protocolo SCStreamDelegate.
    unsafe impl SCStreamDelegate for Saida {
        #[unsafe(method(stream:didStopWithError:))]
        fn parou(&self, _stream: &SCStream, erro: &NSError) {
            let c = &self.ivars().compartilhado;
            if !c.parar.load(Ordering::Relaxed) {
                // -3815: a janela fechou; -3821: o monitor sumiu.
                *travar(&c.erro) = Some(match erro.code() {
                    -3815 | -3821 => ErroCaptura::FonteIndisponivel,
                    _ => ErroCaptura::Sistema(texto_do_erro(Some(erro))),
                });
            }
        }
    }
);

impl Saida {
    fn nova(interno: Arc<Interno>) -> Retained<Self> {
        let este = Self::alloc().set_ivars(interno);
        // SAFETY: `init` do NSObject, chamado uma vez num objeto recém-alocado.
        unsafe { msg_send![super(este), init] }
    }
}

impl Interno {
    fn quadro(&self, amostra: &CMSampleBuffer) {
        let c = &self.compartilhado;
        if c.parar.load(Ordering::Relaxed) {
            return;
        }
        if !quadro_completo(amostra) {
            return;
        }
        // SAFETY: a amostra é válida durante a chamada.
        let Some(imagem) = (unsafe { amostra.image_buffer() }) else {
            return;
        };
        // SAFETY: idem; o tempo vem no relógio do sistema.
        let segundos = unsafe { amostra.presentation_time_stamp().seconds() };
        let tempo_100ns = if segundos.is_finite() {
            (segundos * 10_000_000.0) as i64
        } else {
            agora_100ns()
        };
        let largura = CVPixelBufferGetWidth(&imagem) as u32;
        let altura = CVPixelBufferGetHeight(&imagem) as u32;
        let numero = c.numero.fetch_add(1, Ordering::Relaxed) + 1;
        let mut entrega = travar(&self.entrega);
        if let Some(consumidor) = &mut entrega.consumidor {
            consumidor.quadro(&QuadroGpu {
                imagem: &imagem,
                largura,
                altura,
                tempo_100ns,
            });
        }

        let agora = Instant::now();
        if entrega
            .ultima_previa
            .is_some_and(|t| agora.duration_since(t) < INTERVALO_DA_PREVIA)
        {
            return;
        }
        // Se a interface estiver lendo a prévia agora, pula este quadro.
        let Ok(mut ultimo) = c.ultimo.try_lock() else {
            return;
        };
        let Some(rgba) = copiar_reduzido(&imagem, largura, altura, entrega.lado_maximo) else {
            return;
        };
        let (l, a, _) = tamanho_reduzido(largura, altura, entrega.lado_maximo);
        *ultimo = Some(Quadro {
            largura: l,
            altura: a,
            rgba,
            largura_original: largura,
            altura_original: altura,
            numero,
        });
        drop(ultimo);
        entrega.ultima_previa = Some(agora);
        (entrega.ao_chegar)();
    }
}

/// O quadro traz uma imagem nova? Os "parados" (tela sem mudança), em branco ou de pausa
/// (`SCFrameStatus` diferente de `Complete`) são ignorados.
fn quadro_completo(amostra: &CMSampleBuffer) -> bool {
    // SAFETY: a amostra é válida durante a chamada; a lista de anexos do ScreenCaptureKit é de
    // dicionários com chaves de texto (o NSString da chave é o mesmo objeto que um CFString).
    unsafe {
        let Some(lista) = amostra.sample_attachments_array(false) else {
            return true;
        };
        let lista: &CFArray<CFDictionary<CFString, CFType>> = lista.cast_unchecked();
        let Some(info) = lista.get(0) else {
            return true;
        };
        let chave: &CFString = &*(SCStreamFrameInfoStatus as *const NSString).cast::<CFString>();
        let Some(valor) = info.get(chave) else {
            return true;
        };
        valor
            .downcast_ref::<CFNumber>()
            .and_then(CFNumber::as_i64)
            .is_none_or(|status| status == SCFrameStatus::Complete.0 as i64)
    }
}

/// Lê a imagem BGRA na memória do processador e reduz para a prévia.
fn copiar_reduzido(
    imagem: &CVPixelBuffer,
    largura: u32,
    altura: u32,
    lado_maximo: u32,
) -> Option<Vec<u8>> {
    // SAFETY: trava a memória da imagem só para leitura; destravada logo abaixo.
    if unsafe { CVPixelBufferLockBaseAddress(imagem, CVPixelBufferLockFlags::ReadOnly) } != 0 {
        return None;
    }
    let base = CVPixelBufferGetBaseAddress(imagem);
    let passo_linha = CVPixelBufferGetBytesPerRow(imagem);
    let rgba = (!base.is_null()).then(|| {
        // SAFETY: com a imagem travada, `base` aponta para `altura` linhas de `passo_linha`
        // bytes (formato BGRA de um plano só, como pedido na configuração).
        let dados =
            unsafe { std::slice::from_raw_parts(base.cast::<u8>(), passo_linha * altura as usize) };
        let (_, _, passo) = tamanho_reduzido(largura, altura, lado_maximo);
        bgra_para_rgba(dados, largura, altura, passo_linha, passo)
    });
    // SAFETY: destrava o que foi travado acima, com a mesma opção.
    unsafe { CVPixelBufferUnlockBaseAddress(imagem, CVPixelBufferLockFlags::ReadOnly) };
    rgba
}

/// Agora no relógio do sistema (host time), em 100 ns.
pub fn agora_100ns() -> i64 {
    // SAFETY: função sem argumentos do CoreMedia.
    let segundos = unsafe {
        objc2_core_media::CMClock::host_time_clock()
            .time()
            .seconds()
    };
    (segundos * 10_000_000.0) as i64
}

/// Espera o sistema chamar um bloco de conclusão `(NSError?)`.
fn esperar_conclusao(
    chamar: impl FnOnce(&block2::DynBlock<dyn Fn(*mut NSError)>),
) -> Result<(), String> {
    let (envia, recebe) = mpsc::sync_channel(1);
    let bloco = RcBlock::new(move |erro: *mut NSError| {
        // SAFETY: quando não nulo, o erro é um NSError válido durante a chamada do bloco.
        let erro = unsafe { erro.as_ref() };
        let _ = envia.send(match erro {
            None => Ok(()),
            Some(e) => Err(texto_do_erro(Some(e))),
        });
    });
    chamar(&bloco);
    recebe
        .recv_timeout(ESPERA)
        .unwrap_or_else(|_| Err("o macOS não respondeu".into()))
}

/// Filtro e tamanho (em pixels) de uma fonte.
pub fn filtro_da_fonte(
    conteudo: &SCShareableContent,
    fonte: FonteId,
) -> Result<(Retained<SCContentFilter>, u32, u32), ErroCaptura> {
    // SAFETY: leituras de objetos válidos e criação de filtros com objetos da mesma lista.
    unsafe {
        match fonte {
            FonteId::Monitor(id) => {
                let monitor = conteudo
                    .displays()
                    .iter()
                    .find(|d| d.displayID() as isize == id)
                    .ok_or(ErroCaptura::FonteIndisponivel)?;
                let filtro = filtro_do_monitor(conteudo, &monitor, &[]);
                let (l, a) = pixels_do_monitor(monitor.displayID())
                    .unwrap_or((monitor.width() as u32, monitor.height() as u32));
                Ok((filtro, l, a))
            }
            FonteId::Janela(id) => {
                let janela = conteudo
                    .windows()
                    .iter()
                    .find(|j| j.windowID() as isize == id)
                    .ok_or(ErroCaptura::FonteIndisponivel)?;
                let filtro = SCContentFilter::initWithDesktopIndependentWindow(
                    SCContentFilter::alloc(),
                    &janela,
                );
                let quadro = janela.frame();
                // O macOS 14 diz a escala da janela; antes disso, usa a do monitor principal.
                let escala = if filtro.respondsToSelector(objc2::sel!(pointPixelScale)) {
                    f64::from(filtro.pointPixelScale())
                } else {
                    escala_do_monitor(CGMainDisplayID())
                };
                let l = (quadro.size.width * escala).round().max(2.0) as u32;
                let a = (quadro.size.height * escala).round().max(2.0) as u32;
                Ok((filtro, l, a))
            }
        }
    }
}

/// Filtro de um monitor inteiro. Deixa o Stream de fora (se a opção de esconder estiver ligada)
/// e só inclui os aplicativos de `so_estes`, se a lista não for vazia.
pub fn filtro_do_monitor(
    conteudo: &SCShareableContent,
    monitor: &SCDisplay,
    so_estes: &[Retained<SCRunningApplication>],
) -> Retained<SCContentFilter> {
    let nenhuma_janela = NSArray::<SCWindow>::new();
    // SAFETY: criação de filtros com objetos válidos da mesma lista do sistema.
    unsafe {
        if !so_estes.is_empty() {
            return SCContentFilter::initWithDisplay_includingApplications_exceptingWindows(
                SCContentFilter::alloc(),
                monitor,
                &NSArray::from_retained_slice(so_estes),
                &nenhuma_janela,
            );
        }
        let fora: Vec<Retained<SCRunningApplication>> = if ESCONDER.load(Ordering::Relaxed) {
            conteudo
                .applications()
                .iter()
                .filter(|a| a.processID() as u32 == std::process::id())
                .collect()
        } else {
            Vec::new()
        };
        SCContentFilter::initWithDisplay_excludingApplications_exceptingWindows(
            SCContentFilter::alloc(),
            monitor,
            &NSArray::from_retained_slice(&fora),
            &nenhuma_janela,
        )
    }
}

/// O `SCStream` e a fila onde os quadros chegam. Para a captura ao ser descartado.
pub struct Fluxo {
    stream: Retained<SCStream>,
    _saida: Retained<ProtocolObject<dyn SCStreamOutput>>,
    _fila: DispatchRetained<DispatchQueue>,
}

// SAFETY: o SCStream pode ser parado de qualquer thread (a Apple documenta o ScreenCaptureKit
// como seguro entre threads), e a saída só é usada pela fila do próprio sistema.
unsafe impl Send for Fluxo {}

impl Fluxo {
    /// Cria e liga um `SCStream`. `saida` recebe as amostras do `tipo` pedido numa fila própria.
    pub fn ligar(
        filtro: &SCContentFilter,
        config: &SCStreamConfiguration,
        saida: Retained<ProtocolObject<dyn SCStreamOutput>>,
        delegado: Option<&ProtocolObject<dyn SCStreamDelegate>>,
        tipo: SCStreamOutputType,
        nome_da_fila: &str,
    ) -> Result<Self, String> {
        let fila = DispatchQueue::new(nome_da_fila, None);
        // SAFETY: filtro, configuração, saída e fila são objetos válidos; o SCStream guarda
        // referências a eles enquanto existir.
        let stream = unsafe {
            let stream = SCStream::initWithFilter_configuration_delegate(
                SCStream::alloc(),
                filtro,
                config,
                delegado,
            );
            stream
                .addStreamOutput_type_sampleHandlerQueue_error(&saida, tipo, Some(&fila))
                .map_err(|e| texto_do_erro(Some(&e)))?;
            stream
        };
        esperar_conclusao(|bloco| {
            // SAFETY: o bloco é válido e o sistema guarda uma referência até chamá-lo.
            unsafe { stream.startCaptureWithCompletionHandler(Some(bloco)) }
        })?;
        Ok(Self {
            stream,
            _saida: saida,
            _fila: fila,
        })
    }
}

impl Drop for Fluxo {
    fn drop(&mut self) {
        let _ = esperar_conclusao(|bloco| {
            // SAFETY: o bloco é válido e o sistema guarda uma referência até chamá-lo.
            unsafe { self.stream.stopCaptureWithCompletionHandler(Some(bloco)) }
        });
    }
}

pub struct CapturaSistema {
    compartilhado: Arc<Compartilhado>,
    _fluxo: Fluxo,
}

impl CapturaSistema {
    pub fn iniciar(
        fonte: FonteId,
        opcoes: Opcoes,
        ao_chegar: AoChegarQuadro,
        consumidor: Option<Box<dyn ConsumidorGpu>>,
    ) -> Result<Self, ErroCaptura> {
        let conteudo = conteudo()?;
        let (filtro, largura, altura) = filtro_da_fonte(&conteudo, fonte)?;
        let compartilhado = Arc::new(Compartilhado {
            ultimo: Mutex::new(None),
            erro: Mutex::new(None),
            numero: AtomicU64::new(0),
            parar: AtomicBool::new(false),
        });
        let interno = Arc::new(Interno {
            entrega: Mutex::new(Entrega {
                consumidor,
                ao_chegar,
                lado_maximo: opcoes.lado_maximo,
                ultima_previa: None,
            }),
            compartilhado: Arc::clone(&compartilhado),
        });
        let saida = Saida::nova(interno);
        // SAFETY: configuração de um objeto novo, com valores válidos.
        let config = unsafe {
            let config = SCStreamConfiguration::new();
            config.setWidth(largura as usize & !1);
            config.setHeight(altura as usize & !1);
            config.setMinimumFrameInterval(CMTime::new(1, 60));
            config.setPixelFormat(kCVPixelFormatType_32BGRA);
            config.setShowsCursor(opcoes.mostrar_cursor);
            config.setQueueDepth(5);
            config
        };
        let delegado = ProtocolObject::from_ref(&*saida);
        let fluxo = Fluxo::ligar(
            &filtro,
            &config,
            ProtocolObject::from_retained(saida.clone()),
            Some(delegado),
            SCStreamOutputType::Screen,
            "stream.captura-de-tela",
        )
        .map_err(ErroCaptura::Sistema)?;
        Ok(Self {
            compartilhado,
            _fluxo: fluxo,
        })
    }

    pub fn ultimo_quadro(&self) -> Option<Quadro> {
        travar(&self.compartilhado.ultimo).take()
    }

    pub fn borda(&self) -> Borda {
        Borda::Mostrando
    }

    pub fn erro(&self) -> Option<ErroCaptura> {
        travar(&self.compartilhado.erro).clone()
    }
}

impl Drop for CapturaSistema {
    fn drop(&mut self) {
        self.compartilhado.parar.store(true, Ordering::Relaxed);
    }
}
