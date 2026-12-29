//! Botões que o tema pode mudar: junta os do app com o que a pessoa pediu na linguagem de botões.
//!
//! O tema só escolhe a cara e o lugar. Quem decide se uma ação existe agora é a tela, e um botão
//! que mudou de texto mostra o nome verdadeiro da ação com o mouse em cima.

use eframe::egui::{self, vec2};
use stream_tema::botoes::{Acao, Botao as Mudanca, Lugar};

use crate::visual::atual;
use crate::visual::componentes::{ALTURA, Botao, Cara};
use crate::visual::icones::Icone;

/// Um botão do app, como ele é sem tema.
pub struct Padrao {
    pub acao: Acao,
    pub texto: String,
    pub icone: Icone,
    pub cara: Cara,
    pub lugar: Lugar,
    pub ligado: bool,
}

impl Padrao {
    pub fn novo(acao: Acao, texto: &str, icone: Icone) -> Self {
        Self {
            acao,
            texto: texto.into(),
            icone,
            cara: Cara::Normal,
            lugar: Lugar::Direita,
            ligado: true,
        }
    }

    pub fn cara(mut self, cara: Cara) -> Self {
        self.cara = cara;
        self
    }

    pub fn ligado(mut self, sim: bool) -> Self {
        self.ligado = sim;
        self
    }
}

/// Um botão pronto para desenhar.
pub struct Pronto {
    pub acao: Acao,
    pub texto: String,
    pub icone: Icone,
    pub cara: Cara,
    /// O nome da ação, se o texto na tela for outro.
    pub dica: Option<String>,
    pub ligado: bool,
}

/// Os botões de um lado, na ordem. `lugar: None` traz todos (tela inicial).
pub fn arrumar(padroes: &[Padrao], lugar: Option<Lugar>) -> Vec<Pronto> {
    let v = atual();
    let mut lista = Vec::new();
    let mut por = |p: &Padrao, m: Option<&Mudanca>, posicao: usize, criado: bool| {
        if m.is_some_and(|m| m.escondido) {
            return;
        }
        let onde = m.and_then(|m| m.lugar).unwrap_or(p.lugar);
        if lugar.is_some_and(|l| l != onde) {
            return;
        }
        let texto = m.and_then(|m| m.texto.clone());
        let ordem = m.and_then(|m| m.ordem).map_or(100 + posicao, usize::from);
        lista.push((
            ordem,
            Pronto {
                acao: p.acao,
                dica: texto
                    .as_ref()
                    .is_some_and(|t| *t != p.texto)
                    .then(|| p.texto.clone()),
                texto: texto.unwrap_or_else(|| p.texto.clone()),
                icone: m.and_then(|m| m.icone).map_or(p.icone, Icone::from),
                cara: if criado { Cara::Normal } else { p.cara },
                ligado: p.ligado,
            },
        ));
    };
    for (i, p) in padroes.iter().enumerate() {
        // Os protegidos nunca mudam, mesmo que o leitor de temas deixasse passar.
        let mudanca = v.botoes.mudado(p.acao).filter(|_| !p.acao.protegida());
        por(p, mudanca, i, false);
    }
    for (i, (_, m)) in v.botoes.criados.iter().enumerate() {
        if let Some(p) = padroes.iter().find(|p| p.acao == m.acao)
            && !p.acao.protegida()
        {
            por(p, Some(m), padroes.len() + i, true);
        }
    }
    lista.sort_by_key(|(ordem, _)| *ordem);
    lista.into_iter().map(|(_, p)| p).collect()
}

/// Desenha os botões de um lado de uma barra e devolve a ação clicada. Com `so_icones`, o texto
/// vira a dica (janela estreita).
pub fn barra(ui: &mut egui::Ui, padroes: &[Padrao], lugar: Lugar, so_icones: bool) -> Option<Acao> {
    let mut clicada = None;
    let mut prontos = arrumar(padroes, Some(lugar));
    // À direita, o egui põe da direita para a esquerda.
    if ui.layout().prefer_right_to_left() {
        prontos.reverse();
    }
    for b in &prontos {
        let nome = b.dica.as_deref().unwrap_or(&b.texto);
        let botao = if so_icones {
            Botao::icone(b.icone, nome).minimo(vec2(ALTURA, ALTURA))
        } else {
            Botao::novo(&b.texto)
                .com_icone(b.icone)
                .dica(b.dica.as_deref().unwrap_or_default())
        };
        if botao.cara(b.cara).ativo(b.ligado).mostrar(ui).clicked() {
            clicada = Some(b.acao);
        }
    }
    clicada
}
