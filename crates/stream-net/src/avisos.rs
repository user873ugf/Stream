//! Canal de avisos: mensagens pequenas entre quem transmite e cada pessoa que assiste, dentro
//! da própria conexão direta e cifrada (canal de dados do WebRTC).
//!
//! Um sinal de vida por segundo diz que o outro app está de pé mesmo com a imagem parada. O
//! resto é o que a tela mostra ou os sons avisam: quem está assistindo, quem entrou e saiu,
//! pausa, versão do vídeo e desenhos. Nenhum aviso leva endereço de rede.

use serde::{Deserialize, Serialize};
use std::time::Duration;

use crate::desenho::{Comando, Permissao};
use crate::erros::Causa;

/// Nome do canal de dados.
pub const CANAL: &str = "avisos";
/// De quanto em quanto tempo mandar o sinal de vida.
pub const INTERVALO_DO_SINAL: Duration = Duration::from_secs(1);
/// Sem nenhum sinal por este tempo, a tela mostra "sem sinal".
pub const SEM_SINAL: Duration = Duration::from_secs(5);
/// Maior aviso aceito.
pub const TAMANHO_MAXIMO: usize = 16 * 1024;

/// O que acontece com a imagem de quem transmite.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SituacaoDaImagem {
    #[default]
    Ativa,
    /// Quem transmite pausou: tela preta e sem som.
    Pausada,
    /// A janela ou o monitor sumiu; a sala continua aberta.
    Parada,
}

/// Uma pessoa na lista de quem assiste.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Participante {
    pub id: u64,
    pub nome: String,
    /// Resumo da identidade (`7f3k-q2m9`).
    pub resumo: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "aviso", rename_all = "snake_case")]
pub enum Aviso {
    /// Sinal de vida. De quem transmite, leva a situação da imagem.
    Vivo {
        #[serde(default)]
        imagem: SituacaoDaImagem,
    },
    /// Quem está assistindo agora; `voce` é o número de quem recebe.
    Pessoas {
        voce: u64,
        lista: Vec<Participante>,
    },
    Entrou {
        nome: String,
    },
    Saiu {
        nome: String,
    },
    /// Alguém pediu para assistir (sem dizer quem: ainda não foi aceito).
    Pedido,
    /// Por que quem manda está encerrando.
    Fim {
        causa: Causa,
    },
    /// Quem assiste escolhe a resolução (`None` = automático).
    Resolucao {
        linhas: Option<u16>,
    },
    /// Resolução que esta pessoa está recebendo; `limitada` se não é a que ela pediu; `maximo` é
    /// a de quem transmite.
    Versao {
        linhas: u16,
        limitada: bool,
        #[serde(default)]
        maximo: Option<u16>,
    },
    /// O que esta pessoa pode desenhar agora.
    Permissao {
        permissao: Permissao,
    },
    /// Desenho. De quem assiste, `autor` é ignorado (vale o da conexão).
    Desenho {
        #[serde(default)]
        autor: u64,
        #[serde(default)]
        nome: String,
        comando: Comando,
    },
}

impl Aviso {
    pub fn json(&self) -> Vec<u8> {
        serde_json::to_vec(self).unwrap_or_default()
    }

    /// Avisos desconhecidos (de versões mais novas) são ignorados.
    pub fn ler(dados: &[u8]) -> Option<Self> {
        if dados.len() > TAMANHO_MAXIMO {
            return None;
        }
        serde_json::from_slice(dados).ok()
    }
}

/// O que aconteceu na sala, para os sons e os overlays.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Acontecimento {
    /// Alguém quer assistir. O nome só aparece para quem transmite.
    Pedido(Option<String>),
    /// Você foi aceito (só em quem assiste).
    Aceito,
    Entrou(String),
    Saiu(String),
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn ida_e_volta_e_limites() {
        let aviso = Aviso::Vivo {
            imagem: SituacaoDaImagem::Pausada,
        };
        assert_eq!(Aviso::ler(&aviso.json()), Some(aviso));
        assert_eq!(Aviso::ler(b"{\"aviso\":\"de_amanha\"}"), None);
        assert_eq!(Aviso::ler(&vec![b' '; TAMANHO_MAXIMO + 1]), None);
    }
}
