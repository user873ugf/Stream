//! Criptografia do encontro: o envelope da sala, a identidade de cada pessoa e a chave de cada
//! par (quem transmite + quem assiste).
//!
//! - **Envelope da sala** (XChaCha20-Poly1305 com a chave do convite): o servidor ou os relays
//!   só veem bytes aleatórios. Sem o convite não se lê nem se forja nada.
//! - **Identidade** (Ed25519, guardada no PC): toda mensagem é assinada. Como a descrição da
//!   sessão (SDP) leva a impressão digital do certificado DTLS, a assinatura amarra a conexão
//!   de vídeo à identidade: ninguém consegue se meter no meio sem a chave dela.
//! - **Chave do par** (X25519 efêmero): a oferta e a resposta, que têm os endereços de rede,
//!   vão cifradas só para a outra ponta. Quem também tem o convite não vê o IP de ninguém.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use hkdf::Hkdf;
use sha2::Sha256;
use x25519_dalek::{PublicKey, StaticSecret};

use crate::ErroRede;
use crate::encontro::convite::resumo;

/// Versão do envelope (primeiro byte).
const VERSAO_ENVELOPE: u8 = 2;

pub fn aleatorio<const N: usize>() -> [u8; N] {
    let mut bytes = [0u8; N];
    getrandom::fill(&mut bytes).expect("o sistema sempre tem números aleatórios");
    bytes
}

/// Identidade de quem usa o app: um par de chaves Ed25519 criado na primeira vez e guardado.
#[derive(Clone)]
pub struct Identidade(SigningKey);

impl std::fmt::Debug for Identidade {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Identidade({})", self.resumo())
    }
}

impl Identidade {
    /// Cria uma identidade nova.
    pub fn nova() -> Self {
        Self(SigningKey::from_bytes(&aleatorio()))
    }

    /// Lê os 32 bytes guardados.
    pub fn de_bytes(bytes: [u8; 32]) -> Self {
        Self(SigningKey::from_bytes(&bytes))
    }

    /// Os 32 bytes secretos, para guardar no PC (nunca saem dele).
    pub fn para_bytes(&self) -> [u8; 32] {
        self.0.to_bytes()
    }

    /// Chave pública: é ela que os outros veem e lembram.
    pub fn publica(&self) -> [u8; 32] {
        self.0.verifying_key().to_bytes()
    }

    /// Resumo da chave pública para conferir a olho (`7f3k-q2m9`).
    pub fn resumo(&self) -> String {
        resumo(&self.publica())
    }

    fn assinar(&self, sala: &str, corpo: &[u8]) -> [u8; 64] {
        self.0.sign(&texto_assinado(sala, corpo)).to_bytes()
    }
}

fn texto_assinado(sala: &str, corpo: &[u8]) -> Vec<u8> {
    let mut texto = Vec::with_capacity(16 + sala.len() + corpo.len());
    texto.extend_from_slice(b"stream-v2\0");
    texto.extend_from_slice(sala.as_bytes());
    texto.push(0);
    texto.extend_from_slice(corpo);
    texto
}

/// O que vai dentro do envelope: o corpo (JSON de uma mensagem), quem assinou e a assinatura.
#[derive(serde::Serialize, serde::Deserialize)]
struct Assinado {
    corpo: String,
    identidade: String,
    assinatura: String,
}

/// Cifra e assina uma mensagem para a sala.
pub fn selar(chave_sala: &[u8; 32], sala: &str, identidade: &Identidade, corpo: &str) -> Vec<u8> {
    let assinado = Assinado {
        corpo: corpo.to_string(),
        identidade: B64.encode(identidade.publica()),
        assinatura: B64.encode(identidade.assinar(sala, corpo.as_bytes())),
    };
    let texto = serde_json::to_vec(&assinado).expect("JSON simples");
    let nonce: [u8; 24] = aleatorio();
    let cifra = XChaCha20Poly1305::new(&(*chave_sala).into());
    let cifrado = cifra
        .encrypt(&XNonce::from(nonce), texto.as_slice())
        .expect("cifrar não falha");
    let mut envelope = Vec::with_capacity(1 + 24 + cifrado.len());
    envelope.push(VERSAO_ENVELOPE);
    envelope.extend_from_slice(&nonce);
    envelope.extend_from_slice(&cifrado);
    envelope
}

/// Abre um envelope da sala e confere a assinatura. Devolve o corpo e a chave pública de quem
/// assinou, ou `None` se não for desta sala, estiver adulterado ou com assinatura errada.
pub fn abrir(chave_sala: &[u8; 32], sala: &str, envelope: &[u8]) -> Option<(String, [u8; 32])> {
    if envelope.len() < 1 + 24 + 16 || envelope[0] != VERSAO_ENVELOPE {
        return None;
    }
    let nonce: [u8; 24] = envelope[1..25].try_into().ok()?;
    let cifra = XChaCha20Poly1305::new(&(*chave_sala).into());
    let texto = cifra.decrypt(&XNonce::from(nonce), &envelope[25..]).ok()?;
    let assinado: Assinado = serde_json::from_slice(&texto).ok()?;
    let identidade: [u8; 32] = B64.decode(&assinado.identidade).ok()?.try_into().ok()?;
    let assinatura: [u8; 64] = B64.decode(&assinado.assinatura).ok()?.try_into().ok()?;
    let chave = VerifyingKey::from_bytes(&identidade).ok()?;
    chave
        .verify_strict(
            &texto_assinado(sala, assinado.corpo.as_bytes()),
            &Signature::from_bytes(&assinatura),
        )
        .ok()?;
    Some((assinado.corpo, identidade))
}

/// Chave efêmera X25519 de uma negociação (uma por pessoa, jogada fora depois).
pub struct Efemera {
    segredo: StaticSecret,
    pub publica: [u8; 32],
}

impl Efemera {
    pub fn nova() -> Self {
        let segredo = StaticSecret::from(aleatorio::<32>());
        let publica = PublicKey::from(&segredo).to_bytes();
        Self { segredo, publica }
    }

    /// Chave do par, igual dos dois lados, ligada à sala e às duas chaves públicas.
    pub fn chave_do_par(&self, outra: &[u8; 32], sala: &str) -> Result<ChaveDoPar, ErroRede> {
        let compartilhado = self.segredo.diffie_hellman(&PublicKey::from(*outra));
        if !compartilhado.was_contributory() {
            return Err(ErroRede::interno("chave efêmera inválida"));
        }
        let (a, b) = if self.publica <= *outra {
            (self.publica, *outra)
        } else {
            (*outra, self.publica)
        };
        let mut info = b"stream-par-v2".to_vec();
        info.extend_from_slice(&a);
        info.extend_from_slice(&b);
        let mut chave = [0u8; 32];
        Hkdf::<Sha256>::new(Some(sala.as_bytes()), compartilhado.as_bytes())
            .expand(&info, &mut chave)
            .map_err(|_| ErroRede::interno("tamanho de chave inválido"))?;
        Ok(ChaveDoPar(chave))
    }
}

/// Chave que cifra a oferta e a resposta entre as duas pontas.
pub struct ChaveDoPar([u8; 32]);

impl ChaveDoPar {
    /// Cifra um texto (SDP) e devolve em base64.
    pub fn cifrar(&self, texto: &str) -> String {
        let nonce: [u8; 24] = aleatorio();
        let cifra = XChaCha20Poly1305::new(&self.0.into());
        let mut saida = nonce.to_vec();
        saida.extend(
            cifra
                .encrypt(&XNonce::from(nonce), texto.as_bytes())
                .expect("cifrar não falha"),
        );
        B64.encode(saida)
    }

    pub fn decifrar(&self, base64: &str) -> Result<String, ErroRede> {
        let erro = || ErroRede::interno("a outra ponta mandou dados que não abrem");
        let dados = B64.decode(base64).map_err(|_| erro())?;
        if dados.len() < 24 + 16 {
            return Err(erro());
        }
        let nonce: [u8; 24] = dados[..24].try_into().map_err(|_| erro())?;
        let cifra = XChaCha20Poly1305::new(&self.0.into());
        let texto = cifra
            .decrypt(&XNonce::from(nonce), &dados[24..])
            .map_err(|_| erro())?;
        String::from_utf8(texto).map_err(|_| erro())
    }
}

pub fn b64(bytes: &[u8]) -> String {
    B64.encode(bytes)
}

pub fn de_b64_32(texto: &str) -> Option<[u8; 32]> {
    B64.decode(texto).ok()?.try_into().ok()
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn selar_e_abrir() {
        let chave = aleatorio::<32>();
        let eu = Identidade::nova();
        let envelope = selar(&chave, "sala", &eu, "{\"oi\":1}");
        let (corpo, quem) = abrir(&chave, "sala", &envelope).unwrap();
        assert_eq!(corpo, "{\"oi\":1}");
        assert_eq!(quem, eu.publica());
        // Outra sala, outra chave ou um byte trocado: não abre.
        assert!(abrir(&chave, "outra", &envelope).is_none());
        assert!(abrir(&aleatorio::<32>(), "sala", &envelope).is_none());
        let mut adulterado = envelope.clone();
        let ultimo = adulterado.len() - 1;
        adulterado[ultimo] ^= 1;
        assert!(abrir(&chave, "sala", &adulterado).is_none());
    }

    #[test]
    fn identidade_volta_dos_bytes() {
        let eu = Identidade::nova();
        let de_novo = Identidade::de_bytes(eu.para_bytes());
        assert_eq!(eu.publica(), de_novo.publica());
        assert_eq!(eu.resumo(), de_novo.resumo());
    }

    #[test]
    fn chave_do_par_igual_dos_dois_lados() {
        let (a, b) = (Efemera::nova(), Efemera::nova());
        let ka = a.chave_do_par(&b.publica, "sala").unwrap();
        let kb = b.chave_do_par(&a.publica, "sala").unwrap();
        let cifrado = ka.cifrar("v=0 sdp");
        assert_eq!(kb.decifrar(&cifrado).unwrap(), "v=0 sdp");
        let c = Efemera::nova();
        let kc = c.chave_do_par(&a.publica, "sala").unwrap();
        assert!(kc.decifrar(&cifrado).is_err());
    }
}
