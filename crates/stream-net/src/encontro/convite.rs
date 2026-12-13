//! Código de convite: 16 letras e números aleatórios (80 bits), mostrados em grupos de 4
//! (`k7m2-q9xa-4rtz-p8wd`).
//!
//! Do código saem duas coisas, por um cálculo lento de propósito (Argon2id):
//! - a **sala**: um identificador que o servidor ou os relays veem para juntar os dois lados;
//! - a **chave da sala**: cifra e autentica tudo o que passa por eles.
//!
//! Quem não tem o código não acha a sala nem lê nada; e quem vê a sala (o servidor) não
//! consegue voltar ao código: teria de testar 2⁸⁰ códigos, cada um com o Argon2 no meio.

use argon2::{Algorithm, Argon2, Params, Version};
use hkdf::Hkdf;
use sha2::{Digest, Sha256};

use crate::ErroRede;

/// Alfabeto Crockford: sem `i`, `l`, `o` e `u`, que se confundem com 1, 0 e v.
const ALFABETO: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";

/// Quantos caracteres tem um código.
pub const LETRAS: usize = 16;

/// Um convite já lido: o texto (sem separadores) e o que se tira dele.
#[derive(Clone)]
pub struct Convite {
    texto: String,
    /// Identificador público da sala (SHA-256, em hexadecimal).
    pub sala: String,
    /// Chave que cifra as mensagens da sala.
    pub chave: [u8; 32],
}

impl std::fmt::Debug for Convite {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Nunca escreve o código nem a chave em logs.
        f.debug_struct("Convite").field("sala", &self.sala).finish()
    }
}

impl Convite {
    /// Sorteia um convite novo.
    pub fn novo() -> Result<Self, ErroRede> {
        let mut bytes = [0u8; LETRAS];
        getrandom::fill(&mut bytes)
            .map_err(|e| ErroRede(format!("sem números aleatórios do sistema: {e}")))?;
        let texto: String = bytes
            .iter()
            .map(|b| ALFABETO[usize::from(b & 31)] as char)
            .collect();
        Ok(Self::derivar(texto))
    }

    /// Lê um convite digitado ou colado. Aceita maiúsculas, espaços, traços e o prefixo
    /// `stream:`; troca `o` por 0 e `i`/`l` por 1.
    pub fn ler(entrada: &str) -> Result<Self, ErroRede> {
        let entrada = entrada.trim();
        if entrada.is_empty() {
            return Err(ErroRede("cole o convite de quem está transmitindo".into()));
        }
        let sem_prefixo = entrada
            .strip_prefix("stream:")
            .or_else(|| entrada.strip_prefix("STREAM:"))
            .unwrap_or(entrada);
        let mut texto = String::with_capacity(LETRAS);
        for c in sem_prefixo.chars() {
            let c = match c.to_ascii_lowercase() {
                ' ' | '-' | '_' | '/' => continue,
                'o' => '0',
                'i' | 'l' => '1',
                c => c,
            };
            if !c.is_ascii() || !ALFABETO.contains(&(c as u8)) {
                return Err(ErroRede(format!(
                    "o convite tem um caractere que não existe nele: \"{c}\""
                )));
            }
            texto.push(c);
        }
        if texto.len() != LETRAS {
            return Err(ErroRede(format!(
                "o convite tem {LETRAS} letras e números (ex.: k7m2-q9xa-4rtz-p8wd); este tem {}",
                texto.len()
            )));
        }
        Ok(Self::derivar(texto))
    }

    fn derivar(texto: String) -> Self {
        // Parâmetros recomendados pela OWASP (19 MiB, 2 passadas): dezenas de milissegundos
        // para quem tem o código, caro demais para testar códigos às cegas.
        let parametros = Params::new(19 * 1024, 2, 1, Some(64)).expect("parâmetros válidos");
        let argon = Argon2::new(Algorithm::Argon2id, Version::V0x13, parametros);
        let mut segredo = [0u8; 64];
        argon
            .hash_password_into(texto.as_bytes(), b"stream-convite-v1", &mut segredo)
            .expect("tamanhos válidos");

        let mut hash = Sha256::new();
        hash.update(b"stream-sala-v1");
        hash.update(segredo);
        let sala = hex(&hash.finalize());

        let mut chave = [0u8; 32];
        Hkdf::<Sha256>::new(None, &segredo)
            .expand(b"stream-chave-da-sala-v1", &mut chave)
            .expect("tamanho válido");
        Self { texto, sala, chave }
    }

    /// O código para mostrar e copiar, em grupos de 4: `k7m2-q9xa-4rtz-p8wd`.
    pub fn para_mostrar(&self) -> String {
        self.texto
            .as_bytes()
            .chunks(4)
            .map(|g| std::str::from_utf8(g).unwrap_or_default())
            .collect::<Vec<_>>()
            .join("-")
    }
}

/// Bytes em hexadecimal minúsculo.
pub fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// Resumo curto de uma chave para conferir a olho: 8 caracteres em dois grupos (`7f3k-q2m9`).
pub fn resumo(bytes: &[u8]) -> String {
    let hash = Sha256::digest(bytes);
    // 40 bits = 8 caracteres de 5 bits.
    let mut bits: u64 = 0;
    for b in &hash[..5] {
        bits = (bits << 8) | u64::from(*b);
    }
    let letras: String = (0..8)
        .rev()
        .map(|i| ALFABETO[((bits >> (i * 5)) & 31) as usize] as char)
        .collect();
    format!("{}-{}", &letras[..4], &letras[4..])
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn convite_novo_tem_16_letras_e_le_de_volta() {
        let convite = Convite::novo().unwrap();
        let mostrado = convite.para_mostrar();
        assert_eq!(mostrado.len(), 19);
        let lido = Convite::ler(&mostrado.to_uppercase()).unwrap();
        assert_eq!(lido.sala, convite.sala);
        assert_eq!(lido.chave, convite.chave);
        assert_ne!(Convite::novo().unwrap().sala, convite.sala);
    }

    #[test]
    fn le_com_erros_comuns_de_digitacao() {
        let a = Convite::ler("stream:k7m2 q9xa 4rtz p8wd").unwrap();
        let b = Convite::ler("K7M2-Q9XA-4RTZ-P8WD").unwrap();
        assert_eq!(a.sala, b.sala);
        let c = Convite::ler("1111-0000-1111-0000").unwrap();
        let d = Convite::ler("iliL-oOoO-1111-0000").unwrap();
        assert_eq!(c.sala, d.sala);
        assert!(Convite::ler("").is_err());
        assert!(Convite::ler("k7m2-q9xa").is_err());
        assert!(Convite::ler("k7m2-q9xa-4rtz-p8w!").is_err());
        assert!(Convite::ler("192.168.0.10:47800").is_err());
    }

    #[test]
    fn sala_e_chave_sao_diferentes() {
        let c = Convite::ler("k7m2-q9xa-4rtz-p8wd").unwrap();
        assert_eq!(c.sala.len(), 64);
        assert_ne!(c.sala, hex(&c.chave));
    }

    #[test]
    fn resumo_tem_dois_grupos() {
        let r = resumo(b"chave");
        assert_eq!(r.len(), 9);
        assert_eq!(r, resumo(b"chave"));
        assert_ne!(r, resumo(b"chave2"));
    }
}
