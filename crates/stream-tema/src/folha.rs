//! A folha de estilo: o que cada parte da janela usa, em geral e em cada tela.

use std::collections::BTreeMap;

use crate::leitor::{self, Erro, TipoDeErro};
use crate::valores::{achar, propriedades};
use crate::{MAXIMO_DE_ERROS, MAXIMO_DO_CODIGO};

/// Parte da janela que o tema alcança.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Parte {
    Window,
    Titlebar,
    Sidebar,
    Panel,
    Video,
    Heading,
    Text,
    Button,
    Icon,
    Home,
}

impl Parte {
    pub const TODAS: [Parte; 10] = [
        Parte::Window,
        Parte::Titlebar,
        Parte::Sidebar,
        Parte::Panel,
        Parte::Video,
        Parte::Heading,
        Parte::Text,
        Parte::Button,
        Parte::Icon,
        Parte::Home,
    ];

    pub const fn nome(self) -> &'static str {
        match self {
            Parte::Window => "window",
            Parte::Titlebar => "titlebar",
            Parte::Sidebar => "sidebar",
            Parte::Panel => "panel",
            Parte::Video => "video",
            Parte::Heading => "heading",
            Parte::Text => "text",
            Parte::Button => "button",
            Parte::Icon => "icon",
            Parte::Home => "home",
        }
    }

    pub fn ler(nome: &str) -> Option<Self> {
        Self::TODAS.into_iter().find(|p| p.nome() == nome)
    }
}

/// Tela do app, para mudar uma só.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Tela {
    Start,
    Broadcast,
    Watch,
    Settings,
}

impl Tela {
    pub const TODAS: [Tela; 4] = [Tela::Start, Tela::Broadcast, Tela::Watch, Tela::Settings];

    pub const fn nome(self) -> &'static str {
        match self {
            Tela::Start => "start",
            Tela::Broadcast => "broadcast",
            Tela::Watch => "watch",
            Tela::Settings => "settings",
        }
    }

    pub fn ler(nome: &str) -> Option<Self> {
        Self::TODAS.into_iter().find(|t| t.nome() == nome)
    }
}

/// `button` (todas as telas) ou `watch button` (uma só).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Seletor {
    pub tela: Option<Tela>,
    pub parte: Parte,
}

impl Seletor {
    pub const fn geral(parte: Parte) -> Self {
        Self { tela: None, parte }
    }

    fn ler(texto: &str) -> Option<Self> {
        let mut palavras = texto.split_whitespace();
        let (a, b) = (palavras.next()?, palavras.next());
        if palavras.next().is_some() {
            return None;
        }
        match b {
            None => Parte::ler(a).map(Self::geral),
            // A tela inicial já é uma só: `home` não aceita prefixo.
            Some(b) => Some(Self {
                tela: Some(Tela::ler(a)?),
                parte: Parte::ler(b).filter(|p| *p != Parte::Home)?,
            }),
        }
    }

    fn escrever(self) -> String {
        match self.tela {
            Some(tela) => format!("{} {}", tela.nome(), self.parte.nome()),
            None => self.parte.nome().into(),
        }
    }
}

/// Valores já conferidos. Só entra aqui o que a lista de propriedades aceita.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Folha {
    regras: BTreeMap<Seletor, BTreeMap<&'static str, String>>,
}

impl Folha {
    /// Muda uma propriedade. Devolve `false` (sem mudar nada) se o valor não é aceito.
    pub fn definir(&mut self, seletor: Seletor, propriedade: &str, valor: &str) -> bool {
        let Some((nome, aceita)) = achar(seletor.parte, propriedade) else {
            return false;
        };
        let Some(valor) = aceita.conferir(valor) else {
            return false;
        };
        self.regras.entry(seletor).or_default().insert(nome, valor);
        true
    }

    /// Tira o que vale só para uma tela; ela volta a seguir o geral. `true` se havia algo.
    pub fn limpar_tela(&mut self, tela: Tela) -> bool {
        let antes = self.regras.len();
        self.regras.retain(|s, _| s.tela != Some(tela));
        self.regras.len() != antes
    }

    /// Esta tela tem algo só dela?
    pub fn tem_da_tela(&self, tela: Tela) -> bool {
        self.regras.keys().any(|s| s.tela == Some(tela))
    }

    /// Valor numa tela: o dela, ou o geral.
    pub fn valor(&self, tela: Option<Tela>, parte: Parte, propriedade: &str) -> Option<&str> {
        let em = |tela| {
            self.regras
                .get(&Seletor { tela, parte })
                .and_then(|r| r.get(propriedade))
        };
        tela.and_then(|t| em(Some(t)))
            .or_else(|| em(None))
            .map(String::as_str)
    }

    /// O código desta folha.
    pub fn escrever(&self) -> String {
        let mut saida = String::new();
        for (seletor, regras) in &self.regras {
            if !saida.is_empty() {
                saida.push('\n');
            }
            saida.push_str(&seletor.escrever());
            saida.push_str(" {\n");
            for nome in propriedades(seletor.parte) {
                if let Some(valor) = regras.get(nome) {
                    saida.push_str(&format!("  {nome}: {valor};\n"));
                }
            }
            saida.push_str("}\n");
        }
        saida
    }

    /// Lê um código por cima desta folha: o que ele não diz fica como está. Os trechos com
    /// erro são pulados e contados.
    pub fn ler_por_cima(&self, codigo: &str) -> (Self, Vec<Erro>) {
        let mut folha = self.clone();
        let mut erros = Vec::new();
        if codigo.len() > MAXIMO_DO_CODIGO {
            erros.push(Erro {
                linha: 1,
                tipo: TipoDeErro::Grande,
            });
            return (folha, erros);
        }
        let blocos = leitor::blocos(codigo, &mut erros);
        for bloco in blocos {
            if erros.len() >= MAXIMO_DE_ERROS {
                break;
            }
            let Some(seletor) = Seletor::ler(bloco.cabeca) else {
                erros.push(Erro {
                    linha: bloco.linha,
                    tipo: TipoDeErro::ParteDesconhecida(leitor::resumir(bloco.cabeca)),
                });
                continue;
            };
            for d in bloco.declaracoes {
                if erros.len() >= MAXIMO_DE_ERROS {
                    break;
                }
                let Some((nome, aceita)) = achar(seletor.parte, d.nome) else {
                    erros.push(Erro {
                        linha: d.linha,
                        tipo: TipoDeErro::PropriedadeDesconhecida {
                            parte: seletor.escrever(),
                            nome: leitor::resumir(d.nome),
                        },
                    });
                    continue;
                };
                match aceita.conferir(d.valor) {
                    Some(valor) => {
                        folha.regras.entry(seletor).or_default().insert(nome, valor);
                    }
                    None => erros.push(Erro {
                        linha: d.linha,
                        tipo: TipoDeErro::ValorInvalido {
                            nome: nome.into(),
                            aceita: aceita.exemplo(),
                        },
                    }),
                }
            }
        }
        erros.sort_by_key(|e| e.linha);
        (folha, erros)
    }
}
