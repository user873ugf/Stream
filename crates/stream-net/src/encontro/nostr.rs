//! Encontro descentralizado por relays Nostr públicos.
//!
//! Nostr é uma rede aberta de servidores simples (relays) que repassam "eventos" JSON
//! assinados. Usamos eventos efêmeros (tipo entre 20000 e 29999), que os relays repassam a
//! quem está inscrito e não guardam. Cada abertura do app usa uma chave Nostr descartável, e o
//! conteúdo é o envelope cifrado com a chave do convite: os relays só veem a etiqueta da sala
//! (um hash) e bytes aleatórios.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::Sender;
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use k256::schnorr::SigningKey;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::convite::hex;
use super::cripto::aleatorio;
use super::{Abertura, nova_conexao};
use crate::{Causa, ErroRede};

/// Tipo dos eventos do Stream (faixa efêmera da NIP-01).
const TIPO: u32 = 25763;

fn agora() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Monta e assina um evento Nostr (NIP-01) com o conteúdo e a etiqueta da sala.
fn evento(chave: &SigningKey, sala: &str, conteudo: &str) -> Value {
    let publica = hex(&chave.verifying_key().to_bytes());
    let criado = agora();
    let etiquetas = json!([["t", sala]]);
    let serializado = json!([0, publica, criado, TIPO, etiquetas, conteudo]).to_string();
    let id: [u8; 32] = Sha256::digest(serializado.as_bytes()).into();
    let assinatura = chave
        .sign_raw(&id, &aleatorio())
        .expect("assinar um hash de 32 bytes não falha");
    json!({
        "id": hex(&id),
        "pubkey": publica,
        "created_at": criado,
        "kind": TIPO,
        "tags": etiquetas,
        "content": conteudo,
        "sig": hex(&assinatura.to_bytes()),
    })
}

pub fn abrir(
    relays: &[String],
    sala: &str,
    para_canal: Sender<Vec<u8>>,
    parar: Arc<AtomicBool>,
) -> Result<Abertura, ErroRede> {
    let relays: Vec<String> = relays
        .iter()
        .map(|r| r.trim().to_string())
        .filter(|r| !r.is_empty())
        .collect();
    if relays.is_empty() {
        return Err(ErroRede::nova(
            Causa::SemEncontro,
            "nenhum relay Nostr configurado (veja as Configurações)",
        ));
    }
    let chave = loop {
        if let Ok(c) = SigningKey::from_slice(&aleatorio::<32>()) {
            break c;
        }
    };
    let minha = hex(&chave.verifying_key().to_bytes());
    let id_inscricao = hex(&aleatorio::<8>());

    let mut saidas = Vec::new();
    let mut estados = Vec::new();
    for url in relays {
        let sala_r = sala.to_string();
        let inscricao = id_inscricao.clone();
        let ao_conectar = move || {
            vec![
                json!(["REQ", inscricao, {"kinds": [TIPO], "#t": [sala_r], "since": agora().saturating_sub(30)}])
                    .to_string(),
            ]
        };
        let para_canal = para_canal.clone();
        let minha = minha.clone();
        let sala_r = sala.to_string();
        let ao_receber = move |texto: &str| {
            let Ok(Value::Array(partes)) = serde_json::from_str::<Value>(texto) else {
                return;
            };
            if partes.first().and_then(Value::as_str) != Some("EVENT") {
                return;
            }
            let Some(ev) = partes.get(2) else {
                return;
            };
            // Os relays conferem a assinatura do evento; quem protege o conteúdo é o envelope.
            let da_sala = ev["tags"]
                .as_array()
                .is_some_and(|t| t.iter().any(|t| t[0] == "t" && t[1] == sala_r.as_str()));
            if ev["kind"] != TIPO || ev["pubkey"] == minha.as_str() || !da_sala {
                return;
            }
            if let Some(conteudo) = ev["content"].as_str()
                && let Ok(bytes) = B64.decode(conteudo)
            {
                let _ = para_canal.send(bytes);
            }
        };
        let (saida, estado) = nova_conexao(url, ao_conectar, ao_receber, Arc::clone(&parar))?;
        saidas.push(saida);
        estados.push(estado);
    }

    let sala = sala.to_string();
    let enviar = move |dados: &[u8]| {
        let texto = json!(["EVENT", evento(&chave, &sala, &B64.encode(dados))]).to_string();
        for saida in &saidas {
            let _ = saida.send(texto.clone());
        }
    };
    Ok((Box::new(enviar), estados))
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn evento_tem_id_e_assinatura_validos() {
        let chave = SigningKey::from_slice(&[7u8; 32]).unwrap();
        let ev = evento(&chave, "sala", "conteudo");
        let id = ev["id"].as_str().unwrap();
        let serializado = json!([
            0,
            ev["pubkey"],
            ev["created_at"],
            TIPO,
            ev["tags"],
            "conteudo"
        ])
        .to_string();
        assert_eq!(id, hex(&Sha256::digest(serializado.as_bytes())));
        assert_eq!(ev["sig"].as_str().unwrap().len(), 128);
        // Confere a assinatura BIP-340 com a chave pública.
        let assinatura = k256::schnorr::Signature::try_from(
            (0..64)
                .map(|i| {
                    u8::from_str_radix(&ev["sig"].as_str().unwrap()[i * 2..i * 2 + 2], 16).unwrap()
                })
                .collect::<Vec<_>>()
                .as_slice(),
        )
        .unwrap();
        let id_bytes: Vec<u8> = (0..32)
            .map(|i| u8::from_str_radix(&id[i * 2..i * 2 + 2], 16).unwrap())
            .collect();
        chave
            .verifying_key()
            .verify_raw(&id_bytes, &assinatura)
            .unwrap();
    }
}
