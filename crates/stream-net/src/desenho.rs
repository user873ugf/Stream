//! Desenhos por cima da transmissão. Cada traço é um dado (forma, cor, pontos em fração da
//! imagem), não uma imagem: cada app desenha por cima do vídeo que está mostrando.
//!
//! Quem transmite é quem manda: confere a permissão de cada pessoa e repassa aos outros. Tudo
//! o que chega pela rede passa por [`Comando::conferir`], que limita tamanhos e posições. Um
//! clique só mostra uma marca; nunca mexe no mouse nem no PC de ninguém.

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// Limites do que cabe na lousa e em cada mensagem.
pub const MAX_TRACOS: usize = 400;
pub const MAX_PONTOS: usize = 3000;
pub const MAX_PONTOS_POR_MENSAGEM: usize = 128;
pub const MAX_LETRAS: usize = 200;
/// Quanto tempo a marca de um clique ou do apontador fica na tela.
pub const DURACAO_DA_MARCA: Duration = Duration::from_millis(1800);

/// O que uma pessoa pode fazer. Vale na hora e é conferido no PC de quem transmite.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Permissao {
    #[default]
    SoAssistir,
    Apontar,
    Desenhar,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Forma {
    Lapis,
    MarcaTexto,
    Linha,
    Seta,
    Retangulo,
    Circulo,
    Texto,
}

/// Posição em fração da imagem (0 a 1), que vale para qualquer resolução.
pub type Ponto = [f32; 2];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "acao", rename_all = "snake_case")]
pub enum Comando {
    /// Mostra uma marca que some sozinha. `quadro` é o momento do vídeo que a pessoa via.
    Apontar {
        em: Ponto,
        quadro: i64,
    },
    Comecar {
        id: u32,
        forma: Forma,
        cor: [u8; 3],
        /// Espessura em milésimos da largura da imagem.
        espessura: u8,
        em: Ponto,
        #[serde(default)]
        texto: String,
    },
    /// Mais pontos (lápis e marca-texto) ou a nova ponta (as outras formas).
    Continuar {
        id: u32,
        pontos: Vec<Ponto>,
    },
    Apagar {
        autor: u64,
        id: u32,
    },
    /// Tira o último traço de quem mandou.
    Desfazer,
    /// Tira os traços de `autor`, ou todos.
    Limpar {
        autor: Option<u64>,
    },
}

fn dentro(p: Ponto) -> Option<Ponto> {
    (p[0].is_finite() && p[1].is_finite()).then(|| [p[0].clamp(0.0, 1.0), p[1].clamp(0.0, 1.0)])
}

impl Comando {
    /// Permissão que este comando exige.
    pub fn exige(&self) -> Permissao {
        match self {
            Comando::Apontar { .. } => Permissao::Apontar,
            _ => Permissao::Desenhar,
        }
    }

    /// Limita posições e tamanhos; `None` se o comando não presta.
    pub fn conferir(self) -> Option<Self> {
        Some(match self {
            Comando::Apontar { em, quadro } => Comando::Apontar {
                em: dentro(em)?,
                quadro,
            },
            Comando::Comecar {
                id,
                forma,
                cor,
                espessura,
                em,
                texto,
            } => Comando::Comecar {
                id,
                forma,
                cor,
                espessura: espessura.clamp(1, 60),
                em: dentro(em)?,
                texto: if forma == Forma::Texto {
                    let texto: String = texto
                        .chars()
                        .filter(|c| !crate::nomes::invisivel(*c))
                        .take(MAX_LETRAS)
                        .collect();
                    (!texto.trim().is_empty()).then_some(texto)?
                } else {
                    String::new()
                },
            },
            Comando::Continuar { id, pontos } => {
                if pontos.is_empty() || pontos.len() > MAX_PONTOS_POR_MENSAGEM {
                    return None;
                }
                Comando::Continuar {
                    id,
                    pontos: pontos.into_iter().map(dentro).collect::<Option<_>>()?,
                }
            }
            outro => outro,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Traco {
    /// Quem desenhou (0 é quem transmite).
    pub autor: u64,
    pub id: u32,
    pub forma: Forma,
    pub cor: [u8; 3],
    pub espessura: u8,
    pub pontos: Vec<Ponto>,
    pub texto: String,
}

/// Marca de um clique, que some sozinha.
#[derive(Debug, Clone, PartialEq)]
pub struct Marca {
    pub autor: u64,
    pub nome: String,
    pub em: Ponto,
    pub desde: Instant,
}

/// Tudo o que está desenhado agora.
#[derive(Debug, Clone, Default)]
pub struct Lousa {
    pub tracos: Vec<Traco>,
    pub marcas: Vec<Marca>,
}

impl Lousa {
    /// Aplica um comando já conferido. `pode_tudo` é para quem transmite, que apaga traços dos
    /// outros. Devolve `false` se não mudou nada.
    pub fn aplicar(&mut self, autor: u64, nome: &str, comando: &Comando, pode_tudo: bool) -> bool {
        match comando {
            Comando::Apontar { em, .. } => {
                self.marcas.retain(|m| m.autor != autor);
                self.marcas.push(Marca {
                    autor,
                    nome: nome.to_string(),
                    em: *em,
                    desde: Instant::now(),
                });
                true
            }
            Comando::Comecar {
                id,
                forma,
                cor,
                espessura,
                em,
                texto,
            } => {
                if self.tracos.len() >= MAX_TRACOS || self.achar(autor, *id).is_some() {
                    return false;
                }
                self.tracos.push(Traco {
                    autor,
                    id: *id,
                    forma: *forma,
                    cor: *cor,
                    espessura: *espessura,
                    pontos: vec![*em],
                    texto: texto.clone(),
                });
                true
            }
            Comando::Continuar { id, pontos } => {
                let Some(i) = self.achar(autor, *id) else {
                    return false;
                };
                let traco = &mut self.tracos[i];
                match traco.forma {
                    Forma::Lapis | Forma::MarcaTexto => {
                        let cabem = MAX_PONTOS.saturating_sub(traco.pontos.len());
                        traco.pontos.extend(pontos.iter().take(cabem));
                    }
                    Forma::Texto => {
                        if let Some(p) = pontos.last() {
                            traco.pontos[0] = *p;
                        }
                    }
                    _ => {
                        if let Some(p) = pontos.last() {
                            traco.pontos.truncate(1);
                            traco.pontos.push(*p);
                        }
                    }
                }
                true
            }
            Comando::Apagar { autor: dono, id } => {
                if *dono != autor && !pode_tudo {
                    return false;
                }
                self.achar(*dono, *id).is_some_and(|i| {
                    self.tracos.remove(i);
                    true
                })
            }
            Comando::Desfazer => self
                .tracos
                .iter()
                .rposition(|t| t.autor == autor)
                .is_some_and(|i| {
                    self.tracos.remove(i);
                    true
                }),
            Comando::Limpar { autor: quem } => {
                // Só quem transmite limpa os traços dos outros.
                let quem = if pode_tudo { *quem } else { Some(autor) };
                let antes = self.tracos.len();
                self.tracos.retain(|t| quem.is_some_and(|q| q != t.autor));
                antes != self.tracos.len()
            }
        }
    }

    fn achar(&self, autor: u64, id: u32) -> Option<usize> {
        self.tracos
            .iter()
            .position(|t| t.autor == autor && t.id == id)
    }

    /// Tira as marcas vencidas; devolve se ainda há alguma (a tela precisa se redesenhar).
    pub fn envelhecer(&mut self) -> bool {
        self.marcas.retain(|m| m.desde.elapsed() < DURACAO_DA_MARCA);
        !self.marcas.is_empty()
    }

    /// Os comandos que refazem o que está desenhado, para quem acabou de entrar.
    pub fn refazer(&self) -> Vec<(u64, Comando)> {
        let mut comandos = Vec::new();
        for t in &self.tracos {
            comandos.push((
                t.autor,
                Comando::Comecar {
                    id: t.id,
                    forma: t.forma,
                    cor: t.cor,
                    espessura: t.espessura,
                    em: t.pontos[0],
                    texto: t.texto.clone(),
                },
            ));
            for pontos in t.pontos[1..].chunks(MAX_PONTOS_POR_MENSAGEM) {
                comandos.push((
                    t.autor,
                    Comando::Continuar {
                        id: t.id,
                        pontos: pontos.to_vec(),
                    },
                ));
            }
        }
        comandos
    }
}

/// Limite de envio: um balde de fichas que enche aos poucos.
#[derive(Debug, Clone)]
pub struct Limite {
    fichas: f32,
    maximo: f32,
    por_segundo: f32,
    ultima: Instant,
}

impl Limite {
    pub fn novo(por_segundo: f32, maximo: f32) -> Self {
        Self {
            fichas: maximo,
            maximo,
            por_segundo,
            ultima: Instant::now(),
        }
    }

    pub fn passa(&mut self, agora: Instant) -> bool {
        let segundos = agora.saturating_duration_since(self.ultima).as_secs_f32();
        self.ultima = agora;
        self.fichas = (self.fichas + segundos * self.por_segundo).min(self.maximo);
        if self.fichas < 1.0 {
            return false;
        }
        self.fichas -= 1.0;
        true
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    fn comecar(id: u32, forma: Forma) -> Comando {
        Comando::Comecar {
            id,
            forma,
            cor: [255, 0, 0],
            espessura: 4,
            em: [0.1, 0.1],
            texto: String::new(),
        }
    }

    #[test]
    fn recusa_posicoes_e_tamanhos_absurdos() {
        let nan = Comando::Apontar {
            em: [f32::NAN, 0.0],
            quadro: 0,
        };
        assert_eq!(nan.conferir(), None);
        let longe = Comando::Apontar {
            em: [9.0, -3.0],
            quadro: 0,
        };
        assert!(matches!(
            longe.conferir(),
            Some(Comando::Apontar { em: [1.0, 0.0], .. })
        ));
        let muitos = Comando::Continuar {
            id: 1,
            pontos: vec![[0.0, 0.0]; MAX_PONTOS_POR_MENSAGEM + 1],
        };
        assert_eq!(muitos.conferir(), None);
        assert_eq!(comecar(1, Forma::Texto).conferir(), None, "texto vazio");
    }

    #[test]
    fn cada_um_so_mexe_nos_proprios_tracos() {
        let mut lousa = Lousa::default();
        assert!(lousa.aplicar(1, "Bia", &comecar(1, Forma::Lapis), false));
        assert!(lousa.aplicar(2, "Caio", &comecar(1, Forma::Seta), false));
        assert!(!lousa.aplicar(2, "Caio", &Comando::Apagar { autor: 1, id: 1 }, false));
        assert!(lousa.aplicar(2, "Caio", &Comando::Limpar { autor: None }, false));
        assert_eq!(lousa.tracos.len(), 1, "só os dele saíram");
        assert!(lousa.aplicar(0, "Ana", &Comando::Limpar { autor: None }, true));
        assert!(lousa.tracos.is_empty());
    }

    #[test]
    fn refazer_da_a_mesma_lousa() {
        let mut lousa = Lousa::default();
        lousa.aplicar(1, "Bia", &comecar(7, Forma::Lapis), false);
        for i in 0..5 {
            let pontos = (0..100)
                .map(|j| [i as f32 / 5.0, j as f32 / 100.0])
                .collect();
            lousa.aplicar(1, "Bia", &Comando::Continuar { id: 7, pontos }, false);
        }
        let mut copia = Lousa::default();
        for (autor, comando) in lousa.refazer() {
            assert!(copia.aplicar(autor, "", &comando.conferir().unwrap(), true));
        }
        assert_eq!(copia.tracos, lousa.tracos);
    }

    #[test]
    fn limite_de_envio_enche_aos_poucos() {
        let mut limite = Limite::novo(10.0, 2.0);
        let t = Instant::now();
        assert!(limite.passa(t) && limite.passa(t));
        assert!(!limite.passa(t));
        assert!(limite.passa(t + Duration::from_millis(150)));
    }
}
