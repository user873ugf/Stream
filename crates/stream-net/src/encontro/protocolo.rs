//! Mensagens trocadas pela sala (sempre dentro do envelope cifrado e assinado).
//!
//! ```text
//! quem assiste                                  quem transmite
//!     Pedido (nome, chave efêmera)        ──▶
//!                                         ◀──   NaFila (nome)        → "esperando aprovação"
//!                         (quem transmite clica em Aceitar)
//!                                         ◀──   Aceito (oferta SDP cifrada só para quem pediu)
//!     Resposta (SDP cifrada só para quem  ──▶
//!     transmite)
//!                  … vídeo direto, P2P, por WebRTC (DTLS-SRTP) …
//!     Saiu                                ──▶   (ou ◀── Encerrada, para todos)
//! ```
//!
//! `de` e `para` são números aleatórios de cada abertura do app (não identificam ninguém fora
//! da sala). Quem assiste repete o Pedido de tempos em tempos até ter resposta; quem transmite
//! responde de novo a pedidos repetidos. Assim uma mensagem perdida no caminho não trava nada.

use serde::{Deserialize, Serialize};

/// Por que o pedido não foi aceito.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Recusa {
    /// Quem transmite clicou em Recusar.
    Recusado,
    /// Já há gente demais.
    Cheia,
    /// Deu erro no PC de quem transmite.
    Erro,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "tipo", rename_all = "snake_case")]
pub enum Mensagem {
    Pedido {
        de: String,
        nome: String,
        /// Chave efêmera X25519 de quem pede (base64).
        efemera: String,
    },
    NaFila {
        de: String,
        para: String,
        nome: String,
    },
    Aceito {
        de: String,
        para: String,
        nome: String,
        /// Chave efêmera X25519 de quem transmite (base64).
        efemera: String,
        /// A chave efêmera do pedido que este aceite responde.
        efemera_do_pedido: String,
        /// Oferta SDP cifrada com a chave do par (base64).
        oferta: String,
        /// O que quem transmite descobriu da própria rede ([`crate::Diagnostico`] em JSON),
        /// cifrado com a chave do par. Opcional: só ajuda a explicar uma falha.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        diagnostico: Option<String>,
    },
    Recusado {
        de: String,
        para: String,
        motivo: Recusa,
    },
    Resposta {
        de: String,
        para: String,
        /// A chave efêmera do aceite que esta resposta completa.
        efemera_do_aceito: String,
        /// Resposta SDP cifrada com a chave do par (base64).
        resposta: String,
        /// Como em `Aceito`, do lado de quem assiste.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        diagnostico: Option<String>,
    },
    Saiu {
        de: String,
        para: String,
    },
    Encerrada {
        de: String,
    },
}

impl Mensagem {
    pub fn de(&self) -> &str {
        match self {
            Mensagem::Pedido { de, .. }
            | Mensagem::NaFila { de, .. }
            | Mensagem::Aceito { de, .. }
            | Mensagem::Recusado { de, .. }
            | Mensagem::Resposta { de, .. }
            | Mensagem::Saiu { de, .. }
            | Mensagem::Encerrada { de } => de,
        }
    }

    /// Para quem é (`None` = para todos da sala).
    pub fn para(&self) -> Option<&str> {
        match self {
            Mensagem::Pedido { .. } | Mensagem::Encerrada { .. } => None,
            Mensagem::NaFila { para, .. }
            | Mensagem::Aceito { para, .. }
            | Mensagem::Recusado { para, .. }
            | Mensagem::Resposta { para, .. }
            | Mensagem::Saiu { para, .. } => Some(para),
        }
    }

    pub fn json(&self) -> String {
        serde_json::to_string(self).expect("JSON simples")
    }

    pub fn ler(json: &str) -> Option<Self> {
        serde_json::from_str(json).ok()
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn ida_e_volta_em_json() {
        let m = Mensagem::NaFila {
            de: "a".into(),
            para: "b".into(),
            nome: "Ana".into(),
        };
        let json = m.json();
        assert!(json.contains("\"tipo\":\"na_fila\""));
        assert_eq!(Mensagem::ler(&json), Some(m));
        assert_eq!(Mensagem::ler("{\"tipo\":\"outra\"}"), None);
    }
}
