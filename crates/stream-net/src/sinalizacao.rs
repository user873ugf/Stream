//! Troca das descrições de sessão (SDP) pela conexão TCP.
//!
//! Cada mensagem é um tamanho de 4 bytes (big-endian) seguido do texto em UTF-8. Quem assiste
//! manda `STREAM/1` + a oferta; quem transmite responde `OK` + a resposta, ou `ERRO` + o motivo.

use std::io::{Read, Write};
use std::net::TcpStream;

use crate::ErroRede;

/// Primeira linha da oferta: identifica o app e a versão do protocolo.
pub const VERSAO: &str = "STREAM/1";

/// Maior mensagem aceita (um SDP tem poucos kB).
const MAXIMO: usize = 64 * 1024;

pub fn enviar(tcp: &mut TcpStream, cabecalho: &str, corpo: &str) -> Result<(), ErroRede> {
    let texto = format!("{cabecalho}\n{corpo}");
    let tamanho = u32::try_from(texto.len()).map_err(|_| ErroRede("mensagem grande".into()))?;
    tcp.write_all(&tamanho.to_be_bytes())?;
    tcp.write_all(texto.as_bytes())?;
    tcp.flush()?;
    Ok(())
}

/// Lê uma mensagem e separa o cabeçalho (primeira linha) do corpo.
pub fn receber(tcp: &mut TcpStream) -> Result<(String, String), ErroRede> {
    let mut tamanho = [0u8; 4];
    tcp.read_exact(&mut tamanho)?;
    let tamanho = u32::from_be_bytes(tamanho) as usize;
    if tamanho > MAXIMO {
        return Err(ErroRede("o outro lado mandou uma mensagem inválida".into()));
    }
    let mut dados = vec![0u8; tamanho];
    tcp.read_exact(&mut dados)?;
    let texto = String::from_utf8(dados)
        .map_err(|_| ErroRede("o outro lado mandou uma mensagem inválida".into()))?;
    Ok(match texto.split_once('\n') {
        Some((cabecalho, corpo)) => (cabecalho.to_string(), corpo.to_string()),
        None => (texto, String::new()),
    })
}

#[cfg(test)]
mod testes {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn ida_e_volta() {
        let servidor = TcpListener::bind("127.0.0.1:0").unwrap();
        let endereco = servidor.local_addr().unwrap();
        let cliente = std::thread::spawn(move || {
            let mut tcp = TcpStream::connect(endereco).unwrap();
            enviar(&mut tcp, VERSAO, "v=0\r\nlinha 2").unwrap();
            receber(&mut tcp).unwrap()
        });
        let (mut tcp, _) = servidor.accept().unwrap();
        assert_eq!(
            receber(&mut tcp).unwrap(),
            (VERSAO.to_string(), "v=0\r\nlinha 2".to_string())
        );
        enviar(&mut tcp, "OK", "resposta").unwrap();
        assert_eq!(
            cliente.join().unwrap(),
            ("OK".to_string(), "resposta".to_string())
        );
    }
}
