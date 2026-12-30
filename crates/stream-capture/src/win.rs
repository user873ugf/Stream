//! Captura no Windows 10/11 com Windows Graphics Capture (WGC).
//!
//! Monitores vêm de `EnumDisplayMonitors` e janelas de `EnumWindows`, com o mesmo filtro da
//! troca de janelas (Alt+Tab): visíveis, com título, sem janelas de ferramenta ou ocultas pelo
//! sistema, e sem as do próprio app. Cada captura roda numa thread própria (apartamento MTA);
//! os quadros chegam numa thread do sistema, são copiados da GPU para uma textura de leitura,
//! convertidos para RGBA reduzido e guardados para a interface buscar.
//!
//! Todo `unsafe` aqui é chamada de API do Windows; cada bloco diz por que é seguro.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::mpsc;
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};

use ::windows::Foundation::Metadata::ApiInformation;
use ::windows::Foundation::TypedEventHandler;
use ::windows::Graphics::Capture::{
    Direct3D11CaptureFramePool, GraphicsCaptureAccess, GraphicsCaptureAccessKind,
    GraphicsCaptureItem, GraphicsCaptureSession,
};
use ::windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use ::windows::Graphics::DirectX::DirectXPixelFormat;
use ::windows::Graphics::SizeInt32;
use ::windows::Security::Authorization::AppCapabilityAccess::AppCapabilityAccessStatus;
use ::windows::Win32::Foundation::{CloseHandle, HMODULE, HWND, LPARAM, POINT, RECT, WPARAM};
use ::windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use ::windows::Win32::Graphics::Direct3D11::{
    D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_FLAG,
    D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_MAP_FLAG_DO_NOT_WAIT, D3D11_MAP_READ,
    D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Multithread, ID3D11Texture2D,
};
use ::windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use ::windows::Win32::Graphics::Dxgi::{DXGI_ERROR_WAS_STILL_DRAWING, IDXGIDevice};
use ::windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject,
    EnumDisplayMonitors, GetDC, GetDIBits, GetMonitorInfoW, GetObjectW, HDC, HMONITOR,
    MONITOR_DEFAULTTONEAREST, MONITORINFO, MONITORINFOEXW, MonitorFromPoint, ReleaseDC,
};
use ::windows::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};
use ::windows::Win32::System::Com::CoIncrementMTAUsage;
use ::windows::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};
use ::windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use ::windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use ::windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};
use ::windows::Win32::UI::Shell::ExtractIconExW;
use ::windows::Win32::UI::WindowsAndMessaging::{
    CreateIcon, DestroyIcon, EnumWindows, FindWindowExW, GCLP_HICON, GWL_EXSTYLE, GetClassLongPtrW,
    GetClassNameW, GetIconInfo, GetSystemMetrics, GetWindowLongW, GetWindowTextLengthW,
    GetWindowTextW, GetWindowThreadProcessId, HICON, ICON_BIG, ICON_SMALL, ICONINFO, IsIconic,
    IsWindow, IsWindowVisible, MONITORINFOF_PRIMARY, SM_CXICON, SM_CXSMICON, SMTO_ABORTIFHUNG,
    SYSTEM_METRICS_INDEX, SendMessageTimeoutW, SendMessageW, SetWindowDisplayAffinity,
    WDA_EXCLUDEFROMCAPTURE, WDA_MONITOR, WDA_NONE, WM_GETICON, WM_SETICON, WS_EX_TOOLWINDOW,
};
use ::windows::core::{BOOL, HSTRING, Interface, PCWSTR, PWSTR};
use stream_core::nome_amigavel;

use crate::{
    AoChegarQuadro, AreaDaTela, Borda, ConsumidorGpu, ErroCaptura, Fonte, FonteId, Icone,
    JanelaNaCaptura, Opcoes, Quadro, bgra_para_rgba, tamanho_reduzido,
};

/// Quadro na GPU entregue ao [`ConsumidorGpu`]. A textura (BGRA) pertence ao Windows e só vale
/// durante a chamada: quem precisar dela depois copia para uma textura própria. A parte útil é o
/// retângulo `largura × altura` a partir do canto superior esquerdo (a textura pode ser maior).
pub struct QuadroGpu<'a> {
    pub textura: &'a ID3D11Texture2D,
    pub largura: u32,
    pub altura: u32,
    /// Momento da captura, em unidades de 100 ns (relógio do sistema).
    pub tempo_100ns: i64,
}

impl From<::windows::core::Error> for ErroCaptura {
    fn from(e: ::windows::core::Error) -> Self {
        ErroCaptura::Sistema(format!("{} (0x{:08X})", e.message(), e.code().0))
    }
}

/// Trava um mutex mesmo que outra thread tenha entrado em pânico com ele.
fn travar<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn suportado() -> bool {
    GraphicsCaptureSession::IsSupported().unwrap_or(false)
}

pub fn listar_fontes() -> Result<Vec<Fonte>, ErroCaptura> {
    let mut fontes = listar_monitores();
    fontes.extend(listar_janelas()?);
    Ok(fontes)
}

pub fn esconder_da_captura(janela: isize, esconder: bool) -> Result<JanelaNaCaptura, ErroCaptura> {
    let hwnd = HWND(janela as *mut c_void);
    if !esconder {
        // SAFETY: só passa um HWND; se não for uma janela válida do processo, a API devolve erro.
        unsafe { SetWindowDisplayAffinity(hwnd, WDA_NONE)? };
        return Ok(JanelaNaCaptura::Visivel);
    }
    // Antes do Windows 10 versão 2004 o EXCLUDEFROMCAPTURE vale como MONITOR (janela preta);
    // lá, ou se ele falhar, pede o MONITOR, que existe desde o Windows 7.
    let excluida = windows_2004_ou_mais_novo() && {
        // SAFETY: como acima.
        unsafe { SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) }.is_ok()
    };
    if excluida {
        return Ok(JanelaNaCaptura::Escondida);
    }
    // SAFETY: como acima.
    unsafe { SetWindowDisplayAffinity(hwnd, WDA_MONITOR)? };
    Ok(JanelaNaCaptura::Preta)
}

pub fn esconder_janelas_com_titulo(titulo: &str) {
    let titulo = HSTRING::from(titulo);
    let mut anterior = None;
    // Um limite, para nunca ficar preso se as janelas mudarem durante a busca.
    for _ in 0..32 {
        // SAFETY: o texto vive durante a chamada; as janelas são só identificadores.
        let achada = unsafe { FindWindowExW(None, anterior, PCWSTR::null(), &titulo) };
        let Ok(janela) = achada else { return };
        let mut processo = 0;
        // SAFETY: escreve num u32 nosso.
        unsafe { GetWindowThreadProcessId(janela, Some(&mut processo)) };
        if processo == std::process::id() {
            let _ = esconder_da_captura(janela.0 as isize, true);
        }
        anterior = Some(janela);
    }
}

pub fn lado_do_icone_pequeno() -> u32 {
    lado_do_icone(SM_CXSMICON)
}

fn lado_do_icone(medida: SYSTEM_METRICS_INDEX) -> u32 {
    // SAFETY: só lê uma medida do sistema.
    let lado = unsafe { GetSystemMetrics(medida) };
    u32::try_from(lado).unwrap_or(0).clamp(16, 256)
}

pub fn definir_icone_da_janela(janela: isize, desenhar: impl Fn(u32) -> Vec<u8>) {
    let hwnd = HWND(janela as *mut c_void);
    // A barra de tarefas usa o grande; o Alt+Tab e a lista de janelas podem usar o pequeno.
    for (qual, medida) in [(ICON_BIG, SM_CXICON), (ICON_SMALL, SM_CXSMICON)] {
        let lado = lado_do_icone(medida);
        let Some(icone) = criar_icone(lado, desenhar(lado)) else {
            continue;
        };
        // SAFETY: a janela é do próprio app e desta thread, e o ícone acabou de ser criado. A
        // janela passa a usá-lo; ele só é destruído quando outro toma o lugar.
        let anterior = unsafe {
            SendMessageW(
                hwnd,
                WM_SETICON,
                Some(WPARAM(qual as usize)),
                Some(LPARAM(icone.0 as isize)),
            )
        };
        if anterior.0 != 0 {
            // SAFETY: só esta função põe ícones na janela, então o anterior foi criado aqui e
            // ninguém mais o usa.
            let _ = unsafe { DestroyIcon(HICON(anterior.0 as *mut c_void)) };
        }
    }
}

/// Um ícone quadrado a partir de RGBA.
fn criar_icone(lado: u32, mut pixels: Vec<u8>) -> Option<HICON> {
    let total = lado as usize * lado as usize;
    if pixels.len() != total * 4 {
        return None;
    }
    // O Windows quer BGRA.
    for p in pixels.as_chunks_mut::<4>().0 {
        p.swap(0, 2);
    }
    // Com 32 bits por pixel vale a transparência da cor; a máscara, de 1 bit por pixel e linhas
    // de 16 em 16 bits, fica zerada.
    let mascara = vec![0_u8; (lado as usize).div_ceil(16) * 2 * lado as usize];
    // SAFETY: os dois blocos têm o tamanho que as medidas pedem e vivem durante a chamada, que
    // copia os dados.
    unsafe {
        CreateIcon(
            None,
            lado as i32,
            lado as i32,
            1,
            32,
            mascara.as_ptr(),
            pixels.as_ptr(),
        )
    }
    .ok()
}

/// Windows 10 versão 2004 (build 19041) ou mais novo: o contrato de API universal 10 chegou nele.
fn windows_2004_ou_mais_novo() -> bool {
    ApiInformation::IsApiContractPresentByMajor(
        &"Windows.Foundation.UniversalApiContract".into(),
        10,
    )
    .unwrap_or(false)
}

pub fn borda_pode_ser_desligada() -> bool {
    ApiInformation::IsPropertyPresent(
        &"Windows.Graphics.Capture.GraphicsCaptureSession".into(),
        &"IsBorderRequired".into(),
    )
    .unwrap_or(false)
}

/// Tenta desligar a borda amarela de `sessao` (antes do StartCapture).
fn desligar_borda(sessao: &GraphicsCaptureSession) -> Borda {
    if !borda_pode_ser_desligada() {
        return Borda::SemSuporte;
    }
    // Pede a permissão "sem borda". Apps instalados por pacote precisam declarar uma
    // capacidade no manifesto; se o Windows negar, a borda continua.
    let permissao =
        GraphicsCaptureAccess::RequestAccessAsync(GraphicsCaptureAccessKind::Borderless)
            .and_then(|pedido| pedido.join());
    if !matches!(permissao, Ok(AppCapabilityAccessStatus::Allowed)) {
        return Borda::Negada;
    }
    match sessao.SetIsBorderRequired(false) {
        Ok(()) => Borda::Desligada,
        Err(_) => Borda::SemSuporte,
    }
}

// ---------------------------------------------------------------- monitores

pub fn area_util_do_monitor(x: i32, y: i32) -> Option<AreaDaTela> {
    // SAFETY: só recebe um ponto; com DEFAULTTONEAREST sempre devolve algum monitor.
    let monitor = unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST) };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: `info` é um MONITORINFO com cbSize certo, como a API pede.
    if !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        return None;
    }
    let r = info.rcWork;
    Some(AreaDaTela {
        esquerda: r.left,
        topo: r.top,
        direita: r.right,
        baixo: r.bottom,
    })
}

unsafe extern "system" fn ao_achar_monitor(
    monitor: HMONITOR,
    _: HDC,
    _: *mut RECT,
    dados: LPARAM,
) -> BOOL {
    // SAFETY: `dados` é o endereço do Vec de `listar_monitores`, vivo durante a enumeração.
    let lista = unsafe { &mut *(dados.0 as *mut Vec<HMONITOR>) };
    lista.push(monitor);
    true.into()
}

fn listar_monitores() -> Vec<Fonte> {
    let mut handles: Vec<HMONITOR> = Vec::new();
    // SAFETY: o callback só escreve no Vec, que vive até o fim da chamada.
    let _ = unsafe {
        EnumDisplayMonitors(
            None,
            None,
            Some(ao_achar_monitor),
            LPARAM(&mut handles as *mut _ as isize),
        )
    };

    handles
        .into_iter()
        .enumerate()
        .map(|(i, monitor)| {
            let mut info = MONITORINFOEXW::default();
            info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
            // SAFETY: `info` é um MONITORINFOEXW com cbSize certo, como a API pede.
            let ok = unsafe {
                GetMonitorInfoW(
                    monitor,
                    &mut info as *mut MONITORINFOEXW as *mut MONITORINFO,
                )
            }
            .as_bool();
            let r = info.monitorInfo.rcMonitor;
            Fonte::monitor(
                monitor.0 as isize,
                format!("Monitor {}", i + 1),
                ok.then_some(((r.right - r.left) as u32, (r.bottom - r.top) as u32)),
                ok && info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
            )
        })
        .collect()
}

// ---------------------------------------------------------------- janelas

unsafe extern "system" fn ao_achar_janela(janela: HWND, dados: LPARAM) -> BOOL {
    // SAFETY: `dados` é o endereço do Vec de `listar_janelas`, vivo durante a enumeração.
    let lista = unsafe { &mut *(dados.0 as *mut Vec<HWND>) };
    lista.push(janela);
    true.into()
}

fn listar_janelas() -> Result<Vec<Fonte>, ErroCaptura> {
    let mut handles: Vec<HWND> = Vec::new();
    // SAFETY: o callback só escreve no Vec, que vive até o fim da chamada.
    unsafe {
        EnumWindows(
            Some(ao_achar_janela),
            LPARAM(&mut handles as *mut _ as isize),
        )?
    };

    // SAFETY: sem argumentos.
    let meu_processo = unsafe { GetCurrentProcessId() };
    Ok(handles
        .into_iter()
        .filter_map(|janela| descrever_janela(janela, meu_processo))
        .collect())
}

/// `Some` se a janela deve aparecer na lista (mesmo critério do Alt+Tab).
fn descrever_janela(janela: HWND, meu_processo: u32) -> Option<Fonte> {
    // SAFETY: todas as chamadas abaixo só leem dados da janela; se ela sumir no meio,
    // devolvem zero ou erro, que tratamos como "pular".
    unsafe {
        if !IsWindowVisible(janela).as_bool() {
            return None;
        }
        if GetWindowLongW(janela, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0 {
            return None;
        }
        let mut oculta: u32 = 0;
        if DwmGetWindowAttribute(
            janela,
            DWMWA_CLOAKED,
            &mut oculta as *mut u32 as *mut c_void,
            size_of::<u32>() as u32,
        )
        .is_ok()
            && oculta != 0
        {
            return None;
        }
        let mut processo: u32 = 0;
        GetWindowThreadProcessId(janela, Some(&mut processo));
        if processo == meu_processo {
            return None;
        }

        let mut classe = [0u16; 64];
        let n = GetClassNameW(janela, &mut classe);
        if String::from_utf16_lossy(&classe[..n.max(0) as usize]) == "Progman" {
            return None; // a área de trabalho
        }

        let tamanho = GetWindowTextLengthW(janela);
        if tamanho <= 0 {
            return None;
        }
        let mut texto = vec![0u16; tamanho as usize + 1];
        let n = GetWindowTextW(janela, &mut texto);
        let titulo = String::from_utf16_lossy(&texto[..n.max(0) as usize]);
        if titulo.trim().is_empty() {
            return None;
        }

        let caminho = caminho_do_programa(processo).unwrap_or_default();
        // Os apps da loja aparecem com o nome deste programa do Windows: o título diz mais.
        let aplicativo = if caminho.to_lowercase().ends_with("applicationframehost.exe") {
            titulo.clone()
        } else {
            nome_do_programa(&caminho)
        };
        Some(Fonte::janela(
            janela.0 as isize,
            titulo,
            aplicativo,
            IsIconic(janela).as_bool(),
        ))
    }
}

/// Caminho completo do executável de um processo.
fn caminho_do_programa(processo: u32) -> Option<String> {
    // SAFETY: abre o processo só para consulta e fecha o handle logo depois.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, processo).ok()?;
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
        ok.then(|| String::from_utf16_lossy(&buffer[..tamanho as usize]))
    }
}

/// Nome que o próprio programa dá a si mesmo ("Google Chrome"), ou o do arquivo sem ".exe".
/// Guarda os já lidos: a lista é refeita a cada poucos segundos.
fn nome_do_programa(caminho: &str) -> String {
    static NOMES: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);
    let mut nomes = travar(&NOMES);
    nomes
        .get_or_insert_default()
        .entry(caminho.to_string())
        .or_insert_with(|| {
            let nome = descricao_do_arquivo(caminho).unwrap_or_default();
            nome_amigavel(if nome.trim().is_empty() {
                caminho
            } else {
                &nome
            })
        })
        .clone()
}

/// O campo "Descrição do arquivo" de um executável, no primeiro idioma que ele tiver.
fn descricao_do_arquivo(caminho: &str) -> Option<String> {
    let caminho = HSTRING::from(caminho);
    // SAFETY: os tamanhos vêm do próprio Windows; os ponteiros devolvidos por VerQueryValueW
    // apontam para dentro de `dados`, que vive até o fim, e o tamanho deles é conferido.
    unsafe {
        let tamanho = GetFileVersionInfoSizeW(&caminho, None);
        if tamanho == 0 {
            return None;
        }
        let mut dados = vec![0u8; tamanho as usize];
        GetFileVersionInfoW(&caminho, None, tamanho, dados.as_mut_ptr().cast()).ok()?;
        let consultar = |bloco: &str| -> Option<(*const u16, usize)> {
            let mut ponteiro: *mut c_void = std::ptr::null_mut();
            let mut n = 0u32;
            VerQueryValueW(
                dados.as_ptr().cast(),
                &HSTRING::from(bloco),
                &mut ponteiro,
                &mut n,
            )
            .as_bool()
            .then_some((ponteiro as *const u16, n as usize))
            .filter(|(p, n)| !p.is_null() && *n > 0)
        };
        // Pares (idioma, página de código) de 16 bits; aqui o tamanho vem em bytes.
        let (p, bytes) = consultar("\\VarFileInfo\\Translation")?;
        if bytes < 4 {
            return None;
        }
        let (idioma, pagina) = (p.read_unaligned(), p.add(1).read_unaligned());
        // Nos textos, o tamanho vem em letras.
        let (p, letras) = consultar(&format!(
            "\\StringFileInfo\\{idioma:04x}{pagina:04x}\\FileDescription"
        ))?;
        let texto = String::from_utf16_lossy(std::slice::from_raw_parts(p, letras));
        Some(texto.trim_end_matches('\0').trim().to_string())
    }
}

/// Ícone da janela; se ela não disser qual é, o do executável.
pub fn icone(janela: isize) -> Option<Icone> {
    let hwnd = HWND(janela as *mut c_void);
    // SAFETY: só consultas à janela, com prazo para uma janela travada não segurar esta thread.
    // Os ícones dados pela janela são dela (não se destroem); o do executável é nosso.
    unsafe {
        let mut resposta = 0usize;
        let _ = SendMessageTimeoutW(
            hwnd,
            WM_GETICON,
            WPARAM(ICON_BIG as usize),
            LPARAM(0),
            SMTO_ABORTIFHUNG,
            100,
            Some(&mut resposta),
        );
        if resposta == 0 {
            resposta = GetClassLongPtrW(hwnd, GCLP_HICON);
        }
        if resposta != 0
            && let Some(icone) = pixels_do_icone(HICON(resposta as *mut c_void))
        {
            return Some(icone);
        }
        let mut processo = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut processo));
        let caminho = HSTRING::from(caminho_do_programa(processo)?);
        let mut grande = HICON::default();
        ExtractIconExW(&caminho, 0, Some(&mut grande), None, 1);
        if grande.is_invalid() {
            return None;
        }
        let icone = pixels_do_icone(grande);
        let _ = DestroyIcon(grande);
        icone
    }
}

/// Copia a imagem de um ícone para RGBA.
fn pixels_do_icone(icone: HICON) -> Option<Icone> {
    // SAFETY: GetIconInfo dá duas imagens que passam a ser nossas e são apagadas no fim; os
    // tamanhos pedidos ao GetDIBits são os da própria imagem, e o buffer tem esse tamanho.
    unsafe {
        let mut info = ICONINFO::default();
        GetIconInfo(icone, &mut info).ok()?;
        let copiar = || -> Option<Icone> {
            let mut bitmap = BITMAP::default();
            if info.hbmColor.is_invalid()
                || GetObjectW(
                    info.hbmColor.into(),
                    size_of::<BITMAP>() as i32,
                    Some(&mut bitmap as *mut BITMAP as *mut c_void),
                ) == 0
            {
                return None;
            }
            let (l, a) = (bitmap.bmWidth, bitmap.bmHeight);
            if !(1..=512).contains(&l) || !(1..=512).contains(&a) {
                return None;
            }
            let mut formato = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: l,
                    // Negativa: a primeira linha é a de cima.
                    biHeight: -a,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut dados = vec![0u8; l as usize * a as usize * 4];
            let hdc = GetDC(None);
            let linhas = GetDIBits(
                hdc,
                info.hbmColor,
                0,
                a as u32,
                Some(dados.as_mut_ptr().cast()),
                &mut formato,
                DIB_RGB_COLORS,
            );
            ReleaseDC(None, hdc);
            if linhas != a {
                return None;
            }
            // Ícones antigos não têm transparência: sem nenhum alfa, tudo é opaco.
            let sem_alfa = dados.as_chunks::<4>().0.iter().all(|p| p[3] == 0);
            for p in dados.as_chunks_mut::<4>().0 {
                p.swap(0, 2);
                if sem_alfa {
                    p[3] = 255;
                }
            }
            Some(Icone {
                largura: l as u32,
                altura: a as u32,
                rgba: dados,
            })
        };
        let resultado = copiar();
        let _ = DeleteObject(info.hbmColor.into());
        let _ = DeleteObject(info.hbmMask.into());
        resultado
    }
}

// ---------------------------------------------------------------- captura

/// O que a thread do quadro e a interface dividem.
#[derive(Default)]
struct Compartilhado {
    quadro: Mutex<Option<Quadro>>,
    erro: Mutex<Option<ErroCaptura>>,
    /// Usado só pela thread do quadro (e por `fechar`).
    copiador: Mutex<Option<Copiador>>,
    /// Cópia da prévia, dividida entre a thread do quadro e a interface. A thread do quadro só
    /// usa `try_lock` aqui: ela pode estar segurando o dispositivo D3D11 (o Windows o trava
    /// durante o aviso de quadro), e esperar por este mutex travaria as duas threads.
    leitura: Mutex<Option<Leitura>>,
}

pub struct CapturaSistema {
    compartilhado: Arc<Compartilhado>,
    parar: Option<mpsc::Sender<()>>,
    thread: Option<JoinHandle<()>>,
    borda: Borda,
}

impl CapturaSistema {
    pub fn iniciar(
        fonte: FonteId,
        opcoes: Opcoes,
        ao_chegar: AoChegarQuadro,
        consumidor: Option<Box<dyn ConsumidorGpu>>,
    ) -> Result<Self, ErroCaptura> {
        manter_mta();
        let compartilhado = Arc::new(Compartilhado::default());
        let (parar_tx, parar_rx) = mpsc::channel::<()>();
        let (pronto_tx, pronto_rx) = mpsc::channel::<Result<Borda, ErroCaptura>>();

        let comp = Arc::clone(&compartilhado);
        let thread = thread::Builder::new()
            .name("captura".into())
            .spawn(move || {
                // SAFETY: inicializa o WinRT nesta thread nova; o resultado "já iniciado" é aceito.
                let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
                let comp_fechar = Arc::clone(&comp);
                match Sessao::abrir(fonte, opcoes, ao_chegar, consumidor, comp) {
                    Ok((sessao, borda)) => {
                        let _ = pronto_tx.send(Ok(borda));
                        // Espera o pedido de parar (ou o dono sumir).
                        let _ = parar_rx.recv();
                        sessao.fechar(&comp_fechar);
                    }
                    Err(e) => {
                        let _ = pronto_tx.send(Err(e));
                    }
                }
            })
            .map_err(|e| ErroCaptura::Sistema(e.to_string()))?;

        let resultado = pronto_rx
            .recv()
            .unwrap_or_else(|_| Err(ErroCaptura::Sistema("a thread de captura parou".into())));
        match resultado {
            Ok(borda) => Ok(Self {
                compartilhado,
                parar: Some(parar_tx),
                thread: Some(thread),
                borda,
            }),
            Err(e) => {
                let _ = thread.join();
                Err(e)
            }
        }
    }

    pub fn ultimo_quadro(&self) -> Option<Quadro> {
        let comp = &self.compartilhado;
        // Com a tela parada não chegam quadros novos: a interface colhe a última cópia.
        // (Uma instrução separada para soltar o mutex do quadro antes de colher.)
        let sem_quadro = travar(&comp.quadro).is_none();
        if sem_quadro
            && let Ok(mut leitura) = comp.leitura.try_lock()
            && let Some(leitura) = leitura.as_mut()
        {
            let _ = leitura.colher(comp);
        }
        travar(&comp.quadro).take()
    }

    pub fn borda(&self) -> Borda {
        self.borda
    }

    pub fn erro(&self) -> Option<ErroCaptura> {
        travar(&self.compartilhado.erro).clone()
    }
}

impl Drop for CapturaSistema {
    fn drop(&mut self) {
        drop(self.parar.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Mantém o apartamento multithread (MTA) do COM vivo pelo resto do processo.
///
/// Os objetos da captura são liberados por threads do sistema depois que a thread de captura
/// termina; se o MTA fosse desmontado junto com ela, essa liberação derrubaria o app.
fn manter_mta() {
    static UMA_VEZ: std::sync::Once = std::sync::Once::new();
    UMA_VEZ.call_once(|| {
        // SAFETY: sem argumentos; o cookie não é devolvido porque o MTA fica até o fim do processo.
        let _ = unsafe { CoIncrementMTAUsage() };
    });
}

/// Objetos WinRT de uma captura aberta.
struct Sessao {
    item: GraphicsCaptureItem,
    pool: Direct3D11CaptureFramePool,
    sessao: GraphicsCaptureSession,
    token_quadro: i64,
    token_fechou: i64,
}

const FORMATO: DirectXPixelFormat = DirectXPixelFormat::B8G8R8A8UIntNormalized;
const BUFFERS: i32 = 2;

impl Sessao {
    fn abrir(
        fonte: FonteId,
        opcoes: Opcoes,
        ao_chegar: AoChegarQuadro,
        consumidor: Option<Box<dyn ConsumidorGpu>>,
        comp: Arc<Compartilhado>,
    ) -> Result<(Self, Borda), ErroCaptura> {
        if !suportado() {
            return Err(ErroCaptura::NaoSuportado);
        }
        let item = criar_item(fonte)?;
        let (device, contexto) = criar_d3d11()?;
        let dxgi: IDXGIDevice = device.cast()?;
        // SAFETY: `dxgi` é um dispositivo DXGI válido criado acima.
        let d3d: IDirect3DDevice =
            unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi)? }.cast()?;

        let tamanho = item.Size()?;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&d3d, FORMATO, BUFFERS, tamanho)?;
        let sessao = pool.CreateCaptureSession(&item)?;
        // Opcional: falha em versões antigas do Windows, e tudo bem.
        let _ = sessao.SetIsCursorCaptureEnabled(opcoes.mostrar_cursor);
        let borda = if opcoes.mostrar_borda {
            Borda::Mostrando
        } else {
            desligar_borda(&sessao)
        };

        *travar(&comp.leitura) = Some(Leitura {
            device,
            contexto,
            textura: None,
            pendente: None,
            lado_maximo: opcoes.lado_maximo,
        });
        *travar(&comp.copiador) = Some(Copiador {
            d3d,
            tamanho,
            numero: 0,
            consumidor,
        });
        let comp_quadro = Arc::clone(&comp);
        let avisar = Arc::clone(&ao_chegar);
        let token_quadro = pool.FrameArrived(&TypedEventHandler::new(
            move |pool: ::windows::core::Ref<Direct3D11CaptureFramePool>, _| {
                if let Some(pool) = pool.as_ref() {
                    let resultado = match travar(&comp_quadro.copiador).as_mut() {
                        Some(copiador) => copiador.processar(pool, &comp_quadro),
                        None => Ok(false),
                    };
                    match resultado {
                        Ok(true) => avisar(),
                        Ok(false) => {}
                        Err(e) => {
                            *travar(&comp_quadro.erro) = Some(e);
                            avisar();
                        }
                    }
                }
                Ok(())
            },
        ))?;

        let token_fechou = item.Closed(&TypedEventHandler::new(move |_, _| {
            *travar(&comp.erro) = Some(ErroCaptura::FonteIndisponivel);
            ao_chegar();
            Ok(())
        }))?;

        sessao.StartCapture()?;
        let sessao = Self {
            item,
            pool,
            sessao,
            token_quadro,
            token_fechou,
        };
        Ok((sessao, borda))
    }

    fn fechar(self, comp: &Compartilhado) {
        let _ = self.pool.RemoveFrameArrived(self.token_quadro);
        // Solta o copiador (e o encoder ligado nele) antes de fechar a sessão.
        drop(travar(&comp.copiador).take());
        drop(travar(&comp.leitura).take());
        let _ = self.item.RemoveClosed(self.token_fechou);
        let _ = self.sessao.Close();
        let _ = self.pool.Close();
    }
}

fn criar_item(fonte: FonteId) -> Result<GraphicsCaptureItem, ErroCaptura> {
    let interop = ::windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
    match fonte {
        FonteId::Monitor(m) => {
            // SAFETY: um HMONITOR inválido só faz a API devolver erro.
            unsafe { interop.CreateForMonitor(HMONITOR(m as *mut c_void)) }
                .map_err(|_| ErroCaptura::FonteIndisponivel)
        }
        FonteId::Janela(j) => {
            let janela = HWND(j as *mut c_void);
            // SAFETY: IsWindow aceita qualquer valor; CreateForWindow devolve erro se a janela sumiu.
            unsafe {
                if !IsWindow(Some(janela)).as_bool() {
                    return Err(ErroCaptura::FonteIndisponivel);
                }
                Ok(interop.CreateForWindow(janela)?)
            }
        }
    }
}

fn criar_d3d11() -> Result<(ID3D11Device, ID3D11DeviceContext), ErroCaptura> {
    // Com suporte a vídeo, o encoder usa o mesmo dispositivo (o quadro não sai da GPU).
    // Placas sem esse suporte ainda capturam; só a codificação na placa fica indisponível.
    let (device, contexto) =
        criar_d3d11_com(D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT)
            .or_else(|_| criar_d3d11_com(D3D11_CREATE_DEVICE_BGRA_SUPPORT))?;
    // O encoder usa o dispositivo em outra thread: liga a proteção multithread do contexto.
    if let Ok(multithread) = device.cast::<ID3D11Multithread>() {
        // SAFETY: só liga uma opção do dispositivo.
        let _ = unsafe { multithread.SetMultithreadProtected(true) };
    }
    Ok((device, contexto))
}

fn criar_d3d11_com(
    flags: D3D11_CREATE_DEVICE_FLAG,
) -> Result<(ID3D11Device, ID3D11DeviceContext), ErroCaptura> {
    let mut device = None;
    let mut contexto = None;
    // SAFETY: ponteiros de saída apontam para Options locais.
    unsafe {
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            flags,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut contexto),
        )?;
    }
    match (device, contexto) {
        (Some(d), Some(c)) => Ok((d, c)),
        _ => Err(ErroCaptura::Sistema(
            "o Direct3D 11 não criou o dispositivo".into(),
        )),
    }
}

/// Recebe cada quadro na thread do aviso de quadro: entrega ao encoder e pede a cópia da prévia.
struct Copiador {
    d3d: IDirect3DDevice,
    tamanho: SizeInt32,
    numero: u64,
    consumidor: Option<Box<dyn ConsumidorGpu>>,
}

// SAFETY: o IDirect3DDevice e o consumidor (encoder) não têm afinidade de thread, e o
// Copiador só é usado dentro de um Mutex, uma thread por vez.
unsafe impl Send for Copiador {}

impl Copiador {
    /// `Ok(true)` quando há quadro novo para a interface (pronto ou a caminho).
    fn processar(
        &mut self,
        pool: &Direct3D11CaptureFramePool,
        comp: &Compartilhado,
    ) -> Result<bool, ErroCaptura> {
        // Sem quadro pendente (acontece) não é erro.
        let Ok(quadro) = pool.TryGetNextFrame() else {
            return Ok(false);
        };
        self.numero += 1;

        let tamanho = quadro.ContentSize()?;
        if tamanho != self.tamanho {
            // A janela mudou de tamanho: recria os buffers para os próximos quadros.
            self.tamanho = tamanho;
            pool.Recreate(&self.d3d, FORMATO, BUFFERS, tamanho)?;
        }

        let acesso: IDirect3DDxgiInterfaceAccess = quadro.Surface()?.cast()?;
        // SAFETY: a superfície do quadro é uma textura D3D11 do nosso dispositivo.
        let textura: ID3D11Texture2D = unsafe { acesso.GetInterface()? };
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: `desc` é um destino válido.
        unsafe { textura.GetDesc(&mut desc) };

        let largura = (tamanho.Width.max(1) as u32).min(desc.Width);
        let altura = (tamanho.Height.max(1) as u32).min(desc.Height);

        // Primeiro o encoder, que recebe todos os quadros direto na GPU.
        if let Some(consumidor) = &mut self.consumidor {
            consumidor.quadro(&QuadroGpu {
                textura: &textura,
                largura,
                altura,
                tempo_100ns: quadro.SystemRelativeTime()?.Duration,
            });
        }

        // Prévia: se a interface estiver mexendo na cópia agora, pula este quadro.
        let mut novo = false;
        if let Ok(mut leitura) = comp.leitura.try_lock()
            && let Some(leitura) = leitura.as_mut()
        {
            novo = leitura.colher(comp)?;
            if leitura.pendente.is_none() && travar(&comp.quadro).is_none() {
                leitura.copiar(&textura, &desc, (largura, altura, self.numero))?;
                // Avisa a interface mesmo se a cópia ainda não terminou: ela colhe depois.
                leitura.colher(comp)?;
                novo = true;
            }
        }
        let _ = quadro.Close();
        Ok(novo)
    }
}

/// Cópia de um quadro para a memória da CPU, sem travar a GPU: a cópia pedida num quadro só é
/// lida quando já terminou (num quadro seguinte ou quando a interface pede). Esperar por ela
/// seguraria o dispositivo e atrasaria o encoder.
struct Leitura {
    device: ID3D11Device,
    contexto: ID3D11DeviceContext,
    /// Textura de leitura (STAGING), recriada quando o tamanho muda.
    textura: Option<ID3D11Texture2D>,
    /// Cópia já pedida à GPU e ainda não lida: (largura, altura, número do quadro).
    pendente: Option<(u32, u32, u64)>,
    lado_maximo: u32,
}

impl Leitura {
    fn copiar(
        &mut self,
        origem: &ID3D11Texture2D,
        desc: &D3D11_TEXTURE2D_DESC,
        quadro: (u32, u32, u64),
    ) -> Result<(), ErroCaptura> {
        let leitura = self.textura_de_leitura(desc)?;
        // SAFETY: as duas texturas têm o mesmo tamanho e formato.
        unsafe {
            self.contexto.CopyResource(&leitura, origem);
            self.contexto.Flush();
        }
        self.pendente = Some(quadro);
        Ok(())
    }

    /// Lê a cópia pendente se a GPU já terminou. `Ok(true)` quando guardou um quadro novo.
    fn colher(&mut self, comp: &Compartilhado) -> Result<bool, ErroCaptura> {
        let (Some((largura, altura, numero)), Some(leitura)) = (self.pendente, &self.textura)
        else {
            return Ok(false);
        };
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        let mut mapa = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: `desc` é destino válido; Map sem esperar devolve erro se a cópia não acabou.
        let mapeado = unsafe {
            leitura.GetDesc(&mut desc);
            self.contexto.Map(
                leitura,
                0,
                D3D11_MAP_READ,
                D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32,
                Some(&mut mapa),
            )
        };
        match mapeado {
            Ok(()) => {}
            Err(e) if e.code() == DXGI_ERROR_WAS_STILL_DRAWING => return Ok(false),
            Err(e) => return Err(e.into()),
        }
        let (destino_l, destino_a, passo) = tamanho_reduzido(largura, altura, self.lado_maximo);
        // SAFETY: o mapa é lido só entre Map e Unmap, dentro do tamanho informado
        // (RowPitch × altura da textura).
        let rgba = unsafe {
            let bytes = std::slice::from_raw_parts(
                mapa.pData as *const u8,
                mapa.RowPitch as usize * desc.Height as usize,
            );
            let rgba = bgra_para_rgba(bytes, largura, altura, mapa.RowPitch as usize, passo);
            self.contexto.Unmap(leitura, 0);
            rgba
        };
        self.pendente = None;
        *travar(&comp.quadro) = Some(Quadro {
            largura: destino_l,
            altura: destino_a,
            rgba,
            largura_original: largura,
            altura_original: altura,
            numero,
        });
        Ok(true)
    }

    fn textura_de_leitura(
        &mut self,
        origem: &D3D11_TEXTURE2D_DESC,
    ) -> Result<ID3D11Texture2D, ErroCaptura> {
        if let Some(t) = &self.textura {
            let mut atual = D3D11_TEXTURE2D_DESC::default();
            // SAFETY: `atual` é um destino válido.
            unsafe { t.GetDesc(&mut atual) };
            if atual.Width == origem.Width && atual.Height == origem.Height {
                return Ok(t.clone());
            }
        }
        let desc = D3D11_TEXTURE2D_DESC {
            Width: origem.Width,
            Height: origem.Height,
            MipLevels: 1,
            ArraySize: 1,
            Format: origem.Format,
            SampleDesc: origem.SampleDesc,
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
        };
        let mut textura = None;
        // SAFETY: descrição válida, sem dados iniciais, saída numa Option local.
        unsafe {
            self.device
                .CreateTexture2D(&desc, None, Some(&mut textura))?
        };
        let textura = textura.ok_or_else(|| {
            ErroCaptura::Sistema("o Direct3D 11 não criou a textura de leitura".into())
        })?;
        self.textura = Some(textura.clone());
        Ok(textura)
    }
}
