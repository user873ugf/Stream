//! Captura de tela do Stream.
//!
//! A interface é a mesma em todos os sistemas: [`listar_fontes`] diz o que pode ser
//! capturado (monitores e janelas), [`Captura::iniciar`] começa a capturar uma fonte e
//! [`Captura::ultimo_quadro`] entrega o quadro mais recente. Cada sistema tem um módulo
//! próprio por trás: Windows Graphics Capture no Windows, GStreamer (X11 ou portal do Wayland)
//! no Linux e ScreenCaptureKit no macOS.
//!
//! Cada quadro segue por dois caminhos: um [`ConsumidorGpu`] (o encoder) recebe a textura
//! ainda na memória da GPU, e a prévia local recebe uma cópia reduzida na memória da CPU.

// `unsafe` só é liberado dentro do módulo do sistema (ver Cargo.toml).
#![deny(unsafe_code)]

use std::fmt;
use std::sync::Arc;

#[cfg(windows)]
#[allow(unsafe_code)]
mod win;
#[cfg(windows)]
use win as sistema;
#[cfg(windows)]
pub use win::QuadroGpu;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as sistema;
#[cfg(target_os = "linux")]
pub use linux::QuadroGpu;

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
pub mod mac;
#[cfg(target_os = "macos")]
use mac as sistema;
#[cfg(target_os = "macos")]
pub use mac::QuadroGpu;

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
mod outros;
#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
use outros as sistema;
#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
pub use outros::QuadroGpu;

/// Identifica uma fonte de captura. Os números são os identificadores do sistema
/// (no Windows, `HMONITOR` e `HWND`) e só valem enquanto o monitor ou a janela existirem.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FonteId {
    Monitor(isize),
    Janela(isize),
}

/// Algo que pode ser capturado.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fonte {
    pub id: FonteId,
    /// Título da janela, ou o nome do monitor no sistema (pode ser vazio).
    pub titulo: String,
    /// Nome do aplicativo dono da janela, já para mostrar ("Brave"). Vazio nos monitores.
    pub aplicativo: String,
    /// A janela está minimizada (não há imagem até ela abrir).
    pub minimizada: bool,
    /// Tamanho do monitor em pixels.
    pub tamanho: Option<(u32, u32)>,
    /// O monitor principal.
    pub principal: bool,
}

impl Fonte {
    #[allow(dead_code)]
    fn monitor(id: isize, titulo: String, tamanho: Option<(u32, u32)>, principal: bool) -> Self {
        Self {
            id: FonteId::Monitor(id),
            titulo,
            aplicativo: String::new(),
            minimizada: false,
            tamanho,
            principal,
        }
    }

    #[allow(dead_code)]
    fn janela(id: isize, titulo: String, aplicativo: String, minimizada: bool) -> Self {
        Self {
            id: FonteId::Janela(id),
            // Sem nome de programa, o título é melhor que nada.
            aplicativo: if aplicativo.is_empty() {
                titulo.clone()
            } else {
                aplicativo
            },
            titulo,
            minimizada,
            tamanho: None,
            principal: false,
        }
    }

    /// Quem escolhe a tela ou a janela é o próprio sistema, depois de começar (Wayland).
    pub fn e_escolha_do_sistema(&self) -> bool {
        self.id == ESCOLHA_DO_SISTEMA
    }
}

/// A fonte única do Wayland: o sistema pergunta o que compartilhar.
pub const ESCOLHA_DO_SISTEMA: FonteId = FonteId::Monitor(-1);

/// Ícone de um aplicativo: RGBA, 8 bits por canal, sem pré-multiplicar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Icone {
    pub largura: u32,
    pub altura: u32,
    pub rgba: Vec<u8>,
}

/// Ícone do aplicativo dono de uma janela. Consulta o sistema: chamar fora da thread da
/// interface e guardar o resultado.
pub fn icone(fonte: FonteId) -> Option<Icone> {
    match fonte {
        FonteId::Janela(id) => sistema::icone(id).filter(|i| {
            i.largura > 0
                && i.altura > 0
                && i.rgba.len() == i.largura as usize * i.altura as usize * 4
        }),
        FonteId::Monitor(_) => None,
    }
}

/// Um quadro pronto para mostrar: RGBA, 8 bits por canal, linha após linha, sem folga.
#[derive(Clone)]
pub struct Quadro {
    pub largura: u32,
    pub altura: u32,
    pub rgba: Vec<u8>,
    /// Tamanho real da fonte, antes da redução para a prévia.
    pub largura_original: u32,
    pub altura_original: u32,
    /// Contador de quadros recebidos desde o início da captura.
    pub numero: u64,
}

impl fmt::Debug for Quadro {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Quadro")
            .field("largura", &self.largura)
            .field("altura", &self.altura)
            .field("numero", &self.numero)
            .finish_non_exhaustive()
    }
}

/// O que pode dar errado ao listar ou capturar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ErroCaptura {
    /// Este sistema ainda não tem captura nesta versão do app.
    NaoSuportado,
    /// A fonte sumiu (janela fechada, monitor desconectado).
    FonteIndisponivel,
    /// Erro do sistema, com a mensagem original.
    Sistema(String),
}

impl fmt::Display for ErroCaptura {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ErroCaptura::NaoSuportado => {
                write!(f, "a captura de tela ainda não funciona neste sistema")
            }
            ErroCaptura::FonteIndisponivel => {
                write!(f, "a janela ou o monitor não está mais disponível")
            }
            ErroCaptura::Sistema(msg) => write!(f, "erro do sistema: {msg}"),
        }
    }
}

impl std::error::Error for ErroCaptura {}

/// Chamado a cada quadro novo (por exemplo, para pedir que a interface se redesenhe).
/// Roda numa thread de captura, então precisa ser rápido.
pub type AoChegarQuadro = Arc<dyn Fn() + Send + Sync>;

/// Recebe cada quadro capturado ainda na GPU (no Windows, a textura Direct3D 11), antes da
/// cópia para a prévia. Roda na thread do quadro: deve só enfileirar trabalho na GPU e voltar.
pub trait ConsumidorGpu: Send {
    fn quadro(&mut self, quadro: &QuadroGpu<'_>);
}

/// Opções de uma captura.
#[derive(Debug, Clone, Copy)]
pub struct Opcoes {
    /// O quadro entregue é reduzido para caber neste lado maior (em pixels). 0 = sem redução.
    pub lado_maximo: u32,
    /// Mostrar o cursor do mouse no quadro.
    pub mostrar_cursor: bool,
    /// Deixar o Windows desenhar a borda amarela em volta do que está sendo capturado. Desligar
    /// só funciona onde o Windows permite (ver [`borda_pode_ser_desligada`] e [`Captura::borda`]).
    pub mostrar_borda: bool,
}

impl Default for Opcoes {
    fn default() -> Self {
        Self {
            lado_maximo: 1280,
            mostrar_cursor: true,
            mostrar_borda: true,
        }
    }
}

/// O sistema atual tem captura de tela nesta versão?
pub fn suportado() -> bool {
    sistema::suportado()
}

/// Monitores primeiro, depois as janelas, também as minimizadas (as do próprio app ficam de
/// fora). Pode demorar um pouco: chamar fora da thread da interface.
pub fn listar_fontes() -> Result<Vec<Fonte>, ErroCaptura> {
    sistema::listar_fontes()
}

/// Como uma janela do app aparece nas capturas de tela (desta e de outros programas, como o OBS).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JanelaNaCaptura {
    /// Aparece normalmente.
    Visivel,
    /// Some da captura: no lugar dela aparece o que está atrás (Windows 10 versão 2004 ou mais novo).
    Escondida,
    /// Windows antigo: no lugar da janela a captura mostra um retângulo preto.
    Preta,
}

/// Esconde (ou volta a mostrar) uma janela do próprio app em qualquer captura de tela, para o app
/// não aparecer na transmissão. `janela` é o identificador nativo (no Windows, um `HWND` de
/// janela principal). Em sistemas sem suporte não faz nada e responde [`JanelaNaCaptura::Visivel`].
pub fn esconder_da_captura(janela: isize, esconder: bool) -> Result<JanelaNaCaptura, ErroCaptura> {
    sistema::esconder_da_captura(janela, esconder)
}

/// Esconde da captura as janelas deste programa com este título (os overlays, que não têm um
/// identificador à mão). Só faz algo no Windows: no macOS a captura já deixa o Stream de fora.
pub fn esconder_janelas_com_titulo(titulo: &str) {
    #[cfg(windows)]
    sistema::esconder_janelas_com_titulo(titulo);
    #[cfg(not(windows))]
    let _ = titulo;
}

/// Troca o ícone de uma janela do próprio app, o que a barra de tarefas mostra. `desenhar` recebe o
/// lado em pixels e devolve a imagem em RGBA; é chamado uma vez para cada tamanho que o Windows usa.
#[cfg(windows)]
pub fn definir_icone_da_janela(janela: isize, desenhar: impl Fn(u32) -> Vec<u8>) {
    sistema::definir_icone_da_janela(janela, desenhar);
}

/// Lado, em pixels, dos ícones perto do relógio. `None` onde a barra ajusta qualquer tamanho.
pub fn lado_do_icone_pequeno() -> Option<u32> {
    #[cfg(windows)]
    return Some(sistema::lado_do_icone_pequeno());
    #[cfg(not(windows))]
    None
}

/// O que aconteceu com a borda amarela que o Windows desenha em volta do que é capturado.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Borda {
    /// A borda aparece (o pedido foi mostrar a borda).
    Mostrando,
    /// A borda foi desligada.
    Desligada,
    /// Pediu-se para desligar, mas este Windows não deixa (só Windows 11 ou build 20348+).
    SemSuporte,
    /// Pediu-se para desligar, mas o Windows negou a permissão.
    Negada,
}

/// Este Windows deixa um programa desligar a borda amarela da captura? (Windows 11, ou
/// Windows 10 build 20348 ou mais novo; o Windows 10 22H2 é o build 19045 e não deixa.)
pub fn borda_pode_ser_desligada() -> bool {
    sistema::borda_pode_ser_desligada()
}

/// Retângulo de um monitor em pixels físicos (coordenadas da área de trabalho virtual).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AreaDaTela {
    pub esquerda: i32,
    pub topo: i32,
    pub direita: i32,
    pub baixo: i32,
}

/// Área útil (sem a barra de tarefas) do monitor que contém o ponto `(x, y)`, em pixels físicos,
/// ou do monitor mais perto dele. `None` em sistemas sem suporte.
pub fn area_util_do_monitor(x: i32, y: i32) -> Option<AreaDaTela> {
    sistema::area_util_do_monitor(x, y)
}

/// Uma captura em andamento. Para quando é descartada.
pub struct Captura {
    interna: sistema::CapturaSistema,
}

impl Captura {
    /// Começa a capturar `fonte`. `ao_chegar` é chamado a cada quadro novo da prévia, e o
    /// `consumidor` (se houver) recebe todos os quadros na GPU.
    pub fn iniciar(
        fonte: FonteId,
        opcoes: Opcoes,
        ao_chegar: AoChegarQuadro,
        consumidor: Option<Box<dyn ConsumidorGpu>>,
    ) -> Result<Self, ErroCaptura> {
        Ok(Self {
            interna: sistema::CapturaSistema::iniciar(fonte, opcoes, ao_chegar, consumidor)?,
        })
    }

    /// Retira o quadro mais recente, se chegou um novo desde a última chamada.
    pub fn ultimo_quadro(&self) -> Option<Quadro> {
        self.interna.ultimo_quadro()
    }

    /// Situação da borda amarela nesta captura.
    pub fn borda(&self) -> Borda {
        self.interna.borda()
    }

    /// `Some` quando a captura parou sozinha (janela fechada, erro do sistema).
    pub fn erro(&self) -> Option<ErroCaptura> {
        self.interna.erro()
    }
}

/// Tamanho do quadro reduzido para caber em `lado_maximo`, mantendo a proporção.
/// Reduz por um fator inteiro (2, 3, 4...), que é barato e não deforma a imagem.
pub fn tamanho_reduzido(largura: u32, altura: u32, lado_maximo: u32) -> (u32, u32, u32) {
    let maior = largura.max(altura);
    let passo = if lado_maximo == 0 || maior <= lado_maximo {
        1
    } else {
        maior.div_ceil(lado_maximo)
    };
    (
        largura.div_ceil(passo).max(1),
        altura.div_ceil(passo).max(1),
        passo,
    )
}

/// Converte uma imagem BGRA (com `passo_linha` bytes por linha, como vem da GPU) em RGBA,
/// reduzindo por `passo` (média de cada bloco `passo × passo`). O alfa sai sempre opaco,
/// porque algumas janelas vêm com alfa zerado.
pub fn bgra_para_rgba(
    origem: &[u8],
    largura: u32,
    altura: u32,
    passo_linha: usize,
    passo: u32,
) -> Vec<u8> {
    let passo = passo.max(1) as usize;
    let (largura, altura) = (largura as usize, altura as usize);
    let destino_l = largura.div_ceil(passo);
    let destino_a = altura.div_ceil(passo);
    let mut destino = Vec::with_capacity(destino_l * destino_a * 4);

    if passo == 1 {
        for y in 0..altura {
            let linha = &origem[y * passo_linha..y * passo_linha + largura * 4];
            for px in linha.as_chunks::<4>().0 {
                destino.extend_from_slice(&[px[2], px[1], px[0], 255]);
            }
        }
        return destino;
    }

    for dy in 0..destino_a {
        let y0 = dy * passo;
        let y1 = (y0 + passo).min(altura);
        for dx in 0..destino_l {
            let x0 = dx * passo;
            let x1 = (x0 + passo).min(largura);
            let (mut b, mut g, mut r, mut n) = (0u32, 0u32, 0u32, 0u32);
            for y in y0..y1 {
                let linha = &origem[y * passo_linha..];
                for x in x0..x1 {
                    let i = x * 4;
                    b += u32::from(linha[i]);
                    g += u32::from(linha[i + 1]);
                    r += u32::from(linha[i + 2]);
                    n += 1;
                }
            }
            destino.extend_from_slice(&[(r / n) as u8, (g / n) as u8, (b / n) as u8, 255]);
        }
    }
    destino
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn reduz_mantendo_proporcao() {
        assert_eq!(tamanho_reduzido(1920, 1080, 1280), (960, 540, 2));
        assert_eq!(tamanho_reduzido(3840, 2160, 1280), (1280, 720, 3));
        assert_eq!(tamanho_reduzido(800, 600, 1280), (800, 600, 1));
        assert_eq!(tamanho_reduzido(800, 600, 0), (800, 600, 1));
    }

    #[test]
    fn converte_bgra_sem_reduzir_e_ignora_folga_da_linha() {
        // 2 × 1 pixels, linha com 4 bytes de folga.
        let origem = [10, 20, 30, 0, 40, 50, 60, 0, 99, 99, 99, 99];
        let rgba = bgra_para_rgba(&origem, 2, 1, 12, 1);
        assert_eq!(rgba, vec![30, 20, 10, 255, 60, 50, 40, 255]);
    }

    #[test]
    fn converte_bgra_reduzindo_pela_media() {
        // 2 × 2 pixels viram 1 pixel com a média.
        let origem = [0, 0, 0, 255, 4, 8, 12, 255, 4, 8, 12, 255, 0, 0, 0, 255];
        let rgba = bgra_para_rgba(&origem, 2, 2, 8, 2);
        assert_eq!(rgba, vec![6, 4, 2, 255]);
    }

    #[test]
    fn listar_nao_falha() {
        let fontes = listar_fontes();
        if cfg!(windows) {
            assert!(fontes.is_ok(), "{fontes:?}");
        } else if cfg!(target_os = "linux") {
            // Sem tela (servidor de CI) não há o que capturar; com X11, lista os monitores.
            if std::env::var_os("DISPLAY").is_none()
                && std::env::var_os("WAYLAND_DISPLAY").is_none()
            {
                assert_eq!(fontes, Err(ErroCaptura::NaoSuportado));
            } else if let Ok(fontes) = fontes {
                assert!(!fontes.is_empty());
            }
        } else if cfg!(target_os = "macos") {
            // No servidor de CI não há permissão de gravação de tela: basta não travar.
            let _ = fontes;
        } else {
            assert_eq!(fontes, Err(ErroCaptura::NaoSuportado));
        }
    }
}
