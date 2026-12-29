//! Temas do Stream.
//!
//! Um tema é **só dados**: uma [`Folha`] de estilo (cores, fontes, bordas, fundos, lugares) e uma
//! lista de mudanças de [`botoes`]. As duas podem ser escritas como código, em duas linguagens
//! próprias, e nenhuma delas é executada: o leitor confere cada valor numa lista fechada e o app
//! só desenha o que passou.
//!
//! Este crate não conhece o resto do programa: não abre arquivo, não usa rede, não chama nada
//! do sistema e não tem dependências. Quem lê imagem e fonte do disco é o app, à parte.

pub mod botoes;
mod estilo;
mod folha;
mod leitor;
mod prontos;
mod valores;

pub use estilo::{
    Alinhar, Borda, Caixa, EstiloDeIcone, Estilos, Fonte, Fundo, Glifo, Icones, Inicio, Lado,
    LetrasEm, OndeIcone, Pintura, PosicaoDoIcone, Posicionar, Sombra, TamanhoDaImagem, TipoDeBorda,
};
pub use folha::{Folha, Parte, Seletor, Tela};
pub use leitor::{Erro, TipoDeErro};
pub use prontos::{Pronto, familias};
pub use valores::{Cor, propriedades};

/// Maior código aceito, em bytes.
pub const MAXIMO_DO_CODIGO: usize = 64 * 1024;
/// Erros guardados de uma leitura; passando disto o resto não interessa.
pub const MAXIMO_DE_ERROS: usize = 50;

/// Um tema inteiro.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Tema {
    pub estilo: Folha,
    pub botoes: botoes::Botoes,
}

/// Pares de texto e fundo com contraste menor que 4,5 para 1 (recomendação da WCAG), numa tela.
pub fn pouco_contraste(estilos: &Estilos) -> Vec<Parte> {
    [
        (Parte::Heading, &estilos.heading, &estilos.panel.fundo),
        (Parte::Text, &estilos.text, &estilos.panel.fundo),
        (Parte::Button, &estilos.button.0, &estilos.button.1.fundo),
        (Parte::Sidebar, &estilos.sidebar.0, &estilos.sidebar.1.fundo),
        (Parte::Titlebar, &estilos.titlebar, &estilos.window.fundo),
    ]
    .into_iter()
    .filter(|(_, fonte, fundo)| fundo.cores().iter().any(|c| fonte.cor.contraste(*c) < 4.5))
    .map(|(parte, ..)| parte)
    .collect()
}

#[cfg(test)]
mod testes;
