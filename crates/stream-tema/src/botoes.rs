//! A linguagem de botões: criar, mover, trocar ícone e texto e esconder.
//!
//! ```text
//! change copy-invite { text: "Convite"; icon: estrela; place: left; order: 1; }
//! change organize { hidden: yes; }
//! create tela-cheia-2 { action: fullscreen; text: "Tela toda"; place: right; }
//! ```
//!
//! Um botão só chama uma [`Acao`] da lista fechada, e só quando a pessoa clica: não há condição,
//! repetição, tempo nem clique automático. Os botões que cuidam da privacidade (pausar, encerrar)
//! são protegidos e o tema não os muda nem copia; aceitar, recusar e remover nem existem aqui.

use crate::estilo::Glifo;
use crate::folha::Tela;
use crate::leitor::{self, Erro, TipoDeErro};
use crate::{MAXIMO_DE_ERROS, MAXIMO_DO_CODIGO};

/// Botões criados por um tema, no máximo.
pub const MAXIMO_DE_CRIADOS: usize = 24;
/// Letras do texto de um botão.
pub const MAXIMO_DE_LETRAS: usize = 32;

/// O que um botão do app faz. O tema escolhe entre estas e nada mais.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Acao {
    AbrirTransmitir,
    AbrirAssistir,
    AbrirConfiguracoes,
    Organizar,
    AbrirStream,
    CopiarConvite,
    Desenhar,
    Pausar,
    Encerrar,
    TelaCheia,
    Pip,
    Mudo,
    QuemAssiste,
    DesenharAssistindo,
    Sair,
}

impl Acao {
    pub const TODAS: [Acao; 15] = [
        Acao::AbrirTransmitir,
        Acao::AbrirAssistir,
        Acao::AbrirConfiguracoes,
        Acao::Organizar,
        Acao::AbrirStream,
        Acao::CopiarConvite,
        Acao::Desenhar,
        Acao::Pausar,
        Acao::Encerrar,
        Acao::TelaCheia,
        Acao::Pip,
        Acao::Mudo,
        Acao::QuemAssiste,
        Acao::DesenharAssistindo,
        Acao::Sair,
    ];

    pub const fn nome(self) -> &'static str {
        match self {
            Acao::AbrirTransmitir => "broadcast",
            Acao::AbrirAssistir => "watch",
            Acao::AbrirConfiguracoes => "settings",
            Acao::Organizar => "organize",
            Acao::AbrirStream => "open-stream",
            Acao::CopiarConvite => "copy-invite",
            Acao::Desenhar => "draw",
            Acao::Pausar => "pause",
            Acao::Encerrar => "end",
            Acao::TelaCheia => "fullscreen",
            Acao::Pip => "pip",
            Acao::Mudo => "mute",
            Acao::QuemAssiste => "viewers",
            Acao::DesenharAssistindo => "watch-draw",
            Acao::Sair => "leave",
        }
    }

    pub fn ler(nome: &str) -> Option<Self> {
        Self::TODAS.into_iter().find(|a| a.nome() == nome)
    }

    /// A tela onde a ação existe.
    pub const fn tela(self) -> Tela {
        match self {
            Acao::AbrirTransmitir | Acao::AbrirAssistir | Acao::AbrirConfiguracoes => Tela::Start,
            Acao::Organizar
            | Acao::AbrirStream
            | Acao::CopiarConvite
            | Acao::Desenhar
            | Acao::Pausar
            | Acao::Encerrar => Tela::Broadcast,
            Acao::TelaCheia
            | Acao::Pip
            | Acao::Mudo
            | Acao::QuemAssiste
            | Acao::DesenharAssistindo
            | Acao::Sair => Tela::Watch,
        }
    }

    /// O tema não esconde, não renomeia, não move e não copia.
    pub const fn protegida(self) -> bool {
        matches!(self, Acao::Pausar | Acao::Encerrar | Acao::Sair)
    }

    /// Sem este botão a pessoa ficaria sem saída: pode mudar de cara, mas não sumir.
    pub const fn sempre_visivel(self) -> bool {
        self.protegida()
            || matches!(
                self,
                Acao::AbrirTransmitir
                    | Acao::AbrirAssistir
                    | Acao::AbrirConfiguracoes
                    | Acao::AbrirStream
            )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lugar {
    Esquerda,
    Direita,
}

/// Aparência e lugar de um botão. `None`: como o app decidir.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Botao {
    pub acao: Acao,
    pub texto: Option<String>,
    pub icone: Option<Glifo>,
    pub lugar: Option<Lugar>,
    /// Posição entre os botões do mesmo lugar (menor primeiro).
    pub ordem: Option<u8>,
    pub escondido: bool,
}

impl Botao {
    fn novo(acao: Acao) -> Self {
        Self {
            acao,
            texto: None,
            icone: None,
            lugar: None,
            ordem: None,
            escondido: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Botoes {
    /// Mudanças nos botões do app, um por ação.
    pub mudados: Vec<Botao>,
    /// Botões novos, com o nome dado no código.
    pub criados: Vec<(String, Botao)>,
}

/// O texto de um botão: sem controles nem letras invisíveis que mudam a ordem de leitura.
fn ler_texto(valor: &str) -> Option<String> {
    let texto = valor.strip_prefix('"')?.strip_suffix('"')?.trim();
    let bom = !texto.is_empty()
        && texto.chars().count() <= MAXIMO_DE_LETRAS
        && !texto.chars().any(|c| {
            c.is_control()
                || c == '"'
                || matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
                    | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{ad}' | '\u{61c}')
        });
    bom.then(|| texto.to_string())
}

fn nome_valido(nome: &str) -> bool {
    !nome.is_empty()
        && nome.len() <= 32
        && nome
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

impl Botoes {
    pub fn mudado(&self, acao: Acao) -> Option<&Botao> {
        self.mudados.iter().find(|b| b.acao == acao)
    }

    /// Lê o código inteiro (não soma com o que havia). Um botão com erro é pulado.
    pub fn ler(codigo: &str) -> (Self, Vec<Erro>) {
        let mut botoes = Self::default();
        let mut erros = Vec::new();
        if codigo.len() > MAXIMO_DO_CODIGO {
            erros.push(Erro {
                linha: 1,
                tipo: TipoDeErro::Grande,
            });
            return (botoes, erros);
        }
        for bloco in leitor::blocos(codigo, &mut erros) {
            if erros.len() >= MAXIMO_DE_ERROS {
                break;
            }
            let antes = erros.len();
            let mut erro = |linha, tipo| erros.push(Erro { linha, tipo });
            let mut palavras = bloco.cabeca.split_whitespace();
            let (verbo, nome, sobra) = (palavras.next(), palavras.next(), palavras.next());
            let (criar, nome) = match (verbo, nome, sobra) {
                (Some("create"), Some(nome), None) if nome_valido(nome) => (true, nome),
                (Some("change"), Some(nome), None) => (false, nome),
                _ => {
                    erro(
                        bloco.linha,
                        TipoDeErro::ParteDesconhecida(leitor::resumir(bloco.cabeca)),
                    );
                    continue;
                }
            };
            // Num botão novo a ação vem dentro do bloco; num que já existe, é o nome dele.
            let acao = if criar {
                bloco
                    .declaracoes
                    .iter()
                    .find(|d| d.nome == "action")
                    .map(|d| (d.linha, d.valor))
            } else {
                Some((bloco.linha, nome))
            };
            let Some((linha, texto)) = acao else {
                erro(bloco.linha, TipoDeErro::Falta("action".into()));
                continue;
            };
            let Some(acao) = Acao::ler(texto) else {
                erro(linha, TipoDeErro::AcaoDesconhecida(leitor::resumir(texto)));
                continue;
            };
            if acao.protegida() {
                erro(linha, TipoDeErro::Protegido(acao.nome().into()));
                continue;
            }
            let mut botao = Botao::novo(acao);
            for d in &bloco.declaracoes {
                let invalido = |aceita: &str| TipoDeErro::ValorInvalido {
                    nome: d.nome.into(),
                    aceita: aceita.into(),
                };
                match d.nome {
                    "action" if criar => {}
                    "text" => match ler_texto(d.valor) {
                        Some(t) => botao.texto = Some(t),
                        None => erro(d.linha, invalido("\"…\" (1–32)")),
                    },
                    "icon" => match Glifo::ler(d.valor) {
                        Some(g) => botao.icone = Some(g),
                        None => erro(
                            d.linha,
                            invalido(&Glifo::TODOS.map(Glifo::nome).join(" | ")),
                        ),
                    },
                    "place" => match d.valor {
                        "left" => botao.lugar = Some(Lugar::Esquerda),
                        "right" => botao.lugar = Some(Lugar::Direita),
                        _ => erro(d.linha, invalido("left | right")),
                    },
                    "order" => match d.valor.parse::<u8>() {
                        Ok(n) if n <= 99 => botao.ordem = Some(n),
                        _ => erro(d.linha, invalido("0 … 99")),
                    },
                    "hidden" if !criar => match d.valor {
                        "yes" if acao.sempre_visivel() => {
                            erro(d.linha, TipoDeErro::Protegido(acao.nome().into()));
                        }
                        "yes" => botao.escondido = true,
                        "no" => botao.escondido = false,
                        _ => erro(d.linha, invalido("yes | no")),
                    },
                    outro => erro(
                        d.linha,
                        TipoDeErro::PropriedadeDesconhecida {
                            parte: leitor::resumir(bloco.cabeca),
                            nome: leitor::resumir(outro),
                        },
                    ),
                }
            }
            if erros.len() > antes {
                continue;
            }
            if criar {
                if botoes.criados.len() >= MAXIMO_DE_CRIADOS {
                    erros.push(Erro {
                        linha: bloco.linha,
                        tipo: TipoDeErro::Demais,
                    });
                    break;
                }
                botoes.criados.retain(|(n, _)| n != nome);
                botoes.criados.push((nome.to_string(), botao));
            } else {
                botoes.mudados.retain(|b| b.acao != acao);
                botoes.mudados.push(botao);
            }
        }
        erros.sort_by_key(|e| e.linha);
        (botoes, erros)
    }

    pub fn escrever(&self) -> String {
        let mut saida = String::new();
        let mut bloco = |cabeca: String, criado: bool, b: &Botao| {
            if !saida.is_empty() {
                saida.push('\n');
            }
            saida.push_str(&format!("{cabeca} {{\n"));
            let mut linha = |nome: &str, valor: String| {
                saida.push_str(&format!("  {nome}: {valor};\n"));
            };
            if criado {
                linha("action", b.acao.nome().into());
            }
            if let Some(t) = &b.texto {
                linha("text", format!("\"{t}\""));
            }
            if let Some(g) = b.icone {
                linha("icon", g.nome().into());
            }
            if let Some(l) = b.lugar {
                linha(
                    "place",
                    match l {
                        Lugar::Esquerda => "left".into(),
                        Lugar::Direita => "right".into(),
                    },
                );
            }
            if let Some(n) = b.ordem {
                linha("order", n.to_string());
            }
            if b.escondido {
                linha("hidden", "yes".into());
            }
            saida.push_str("}\n");
        };
        for b in &self.mudados {
            bloco(format!("change {}", b.acao.nome()), false, b);
        }
        for (nome, b) in &self.criados {
            bloco(format!("create {nome}"), true, b);
        }
        saida
    }
}
