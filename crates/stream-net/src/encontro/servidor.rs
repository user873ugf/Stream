//! Cliente do servidor de encontro (`stream-signal`). O protocolo está descrito em
//! `crates/stream-signal/PROTOCOLO.md`: mensagens JSON por WebSocket, `entrar` numa sala e
//! `enviar` bytes (base64) que o servidor repassa aos outros da sala.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::Sender;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use serde_json::{Value, json};

use super::{Abertura, PORTA_DO_SERVIDOR, nova_conexao};
use crate::{Causa, ErroRede};

/// Completa o endereço digitado: `host` → `ws://host:47900`, `host:porta` → `ws://host:porta`.
pub fn normalizar(endereco: &str) -> Result<String, ErroRede> {
    let endereco = endereco.trim().trim_end_matches('/');
    if endereco.is_empty() {
        return Err(ErroRede::nova(
            Causa::SemEncontro,
            "escolha o endereço do servidor de encontro nas Configurações",
        ));
    }
    if endereco.starts_with("ws://") || endereco.starts_with("wss://") {
        return Ok(endereco.to_string());
    }
    if endereco.contains("://") {
        return Err(ErroRede::nova(
            Causa::SemEncontro,
            "o endereço do servidor começa com ws:// ou wss://",
        ));
    }
    let tem_porta = endereco
        .rsplit_once(':')
        .is_some_and(|(_, p)| p.parse::<u16>().is_ok())
        && !endereco.ends_with(']');
    Ok(if tem_porta {
        format!("ws://{endereco}")
    } else {
        format!("ws://{endereco}:{PORTA_DO_SERVIDOR}")
    })
}

pub fn abrir(
    endereco: &str,
    sala: &str,
    para_canal: Sender<Vec<u8>>,
    parar: Arc<AtomicBool>,
) -> Result<Abertura, ErroRede> {
    let url = normalizar(endereco)?;
    let entrar = json!({"tipo": "entrar", "sala": sala}).to_string();
    let (saida, estado) = nova_conexao(
        url,
        move || vec![entrar.clone()],
        move |texto| {
            let Ok(valor) = serde_json::from_str::<Value>(texto) else {
                return;
            };
            if valor["tipo"] == "mensagem"
                && let Some(dados) = valor["dados"].as_str()
                && let Ok(bytes) = B64.decode(dados)
            {
                let _ = para_canal.send(bytes);
            }
        },
        parar,
    )?;
    let enviar = move |dados: &[u8]| {
        let _ = saida.send(json!({"tipo": "enviar", "dados": B64.encode(dados)}).to_string());
    };
    Ok((Box::new(enviar), vec![estado]))
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn completa_o_endereco() {
        assert_eq!(normalizar("meu.host").unwrap(), "ws://meu.host:47900");
        assert_eq!(normalizar("127.0.0.1:5000").unwrap(), "ws://127.0.0.1:5000");
        assert_eq!(normalizar("wss://x.com/").unwrap(), "wss://x.com");
        assert!(normalizar("").is_err());
        assert!(normalizar("http://x.com").is_err());
    }
}
