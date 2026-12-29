//! Conexão WebSocket (ws:// ou wss://) mantida numa thread, com reconexão automática.
//!
//! Usada pelo cliente do servidor de encontro e pelos relays Nostr. A thread lê com um prazo
//! curto para também poder enviar o que chegar na fila de saída, e termina quando a fila de
//! saída é fechada (depois de mandar o que ainda estava nela, como o aviso de "encerrada").

use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use tungstenite::client::IntoClientRequest;
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};

use crate::sessao::travar;

/// Situação de uma conexão, para a tela.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EstadoLink {
    Conectando,
    Conectado,
    Erro(String),
}

pub type Estado = Arc<Mutex<EstadoLink>>;

const PRAZO_PARA_CONECTAR: Duration = Duration::from_secs(6);
const PRAZO_DE_LEITURA: Duration = Duration::from_millis(40);
const INTERVALO_DE_PING: Duration = Duration::from_secs(20);

type Ws = WebSocket<MaybeTlsStream<TcpStream>>;

/// Maior mensagem aceita do servidor ou do relay. Um SDP cifrado tem poucos kB; sem limite, um
/// relay com defeito poderia encher a memória.
const MAX_MENSAGEM: usize = 256 * 1024;

fn limites() -> tungstenite::protocol::WebSocketConfig {
    tungstenite::protocol::WebSocketConfig::default()
        .max_message_size(Some(MAX_MENSAGEM))
        .max_frame_size(Some(MAX_MENSAGEM))
}

/// Abre a conexão WebSocket (com TLS se for `wss://`).
fn conectar(url: &str) -> Result<Ws, String> {
    // O rustls precisa saber qual criptografia usar no processo (usamos a do aws-lc). Se outra
    // parte do app já escolheu, vale a escolha dela.
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let pedido = url
        .into_client_request()
        .map_err(|e| format!("endereço inválido \"{url}\": {e}"))?;
    let uri = pedido.uri().clone();
    let host = uri
        .host()
        .ok_or_else(|| format!("endereço sem servidor: \"{url}\""))?
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_string();
    let seguro = uri.scheme_str() == Some("wss");
    let porta = uri.port_u16().unwrap_or(if seguro { 443 } else { 80 });
    let enderecos: Vec<_> = (host.as_str(), porta)
        .to_socket_addrs()
        .map_err(|_| format!("não achei o endereço {host}"))?
        .collect();
    let mut ultimo_erro = String::from("sem endereço");
    for endereco in enderecos {
        match TcpStream::connect_timeout(&endereco, PRAZO_PARA_CONECTAR) {
            Ok(tcp) => {
                let _ = tcp.set_nodelay(true);
                tcp.set_read_timeout(Some(PRAZO_PARA_CONECTAR))
                    .map_err(|e| e.to_string())?;
                tcp.set_write_timeout(Some(PRAZO_PARA_CONECTAR))
                    .map_err(|e| e.to_string())?;
                let (mut ws, _) =
                    tungstenite::client_tls_with_config(pedido, tcp, Some(limites()), None)
                        .map_err(|e| format!("{host} não aceitou a conexão: {e}"))?;
                // No próprio socket: no Windows, o prazo não vale para cópias (`try_clone`).
                let socket = match ws.get_mut() {
                    MaybeTlsStream::Plain(s) => s,
                    MaybeTlsStream::Rustls(s) => &mut s.sock,
                    _ => return Err("tipo de conexão inesperado".into()),
                };
                socket
                    .set_read_timeout(Some(PRAZO_DE_LEITURA))
                    .map_err(|e| e.to_string())?;
                return Ok(ws);
            }
            Err(e) => ultimo_erro = format!("{host}:{porta} não respondeu ({e})"),
        }
    }
    Err(ultimo_erro)
}

fn esperou_demais(e: &tungstenite::Error) -> bool {
    matches!(e, tungstenite::Error::Io(io) if matches!(
        io.kind(),
        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
    ))
}

/// Mantém a conexão até a fila de saída fechar (ou `parar`). A cada (re)conexão manda as
/// mensagens de `ao_conectar`; cada texto recebido vai para `ao_receber`.
pub fn manter(
    url: String,
    saida: Receiver<String>,
    ao_conectar: impl Fn() -> Vec<String>,
    mut ao_receber: impl FnMut(&str),
    estado: Estado,
    parar: Arc<AtomicBool>,
) {
    let mut espera = Duration::from_secs(1);
    loop {
        if parar.load(Ordering::Relaxed) {
            return;
        }
        *travar(&estado) = EstadoLink::Conectando;
        let mut ws = match conectar(&url) {
            Ok(c) => c,
            Err(e) => {
                *travar(&estado) = EstadoLink::Erro(e);
                if !cochilar(espera, &parar) {
                    return;
                }
                espera = (espera * 2).min(Duration::from_secs(30));
                continue;
            }
        };
        *travar(&estado) = EstadoLink::Conectado;
        espera = Duration::from_secs(1);
        let motivo = conversar(&mut ws, &saida, &ao_conectar, &mut ao_receber);
        match motivo {
            Fim::SaidaFechada => {
                let _ = ws.close(None);
                let _ = ws.flush();
                return;
            }
            Fim::Caiu(e) => {
                *travar(&estado) = EstadoLink::Erro(e);
                if !cochilar(espera, &parar) {
                    return;
                }
            }
        }
    }
}

enum Fim {
    SaidaFechada,
    Caiu(String),
}

fn conversar(
    ws: &mut Ws,
    saida: &Receiver<String>,
    ao_conectar: &impl Fn() -> Vec<String>,
    ao_receber: &mut impl FnMut(&str),
) -> Fim {
    for texto in ao_conectar() {
        if let Err(e) = ws.send(Message::text(texto)) {
            return Fim::Caiu(format!("a conexão caiu: {e}"));
        }
    }
    let mut ultimo_ping = Instant::now();
    loop {
        loop {
            match saida.try_recv() {
                Ok(texto) => {
                    if let Err(e) = ws.send(Message::text(texto)) {
                        return Fim::Caiu(format!("a conexão caiu: {e}"));
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return Fim::SaidaFechada,
            }
        }
        if ultimo_ping.elapsed() > INTERVALO_DE_PING {
            ultimo_ping = Instant::now();
            if let Err(e) = ws.send(Message::Ping(Vec::new().into())) {
                return Fim::Caiu(format!("a conexão caiu: {e}"));
            }
        }
        match ws.read() {
            Ok(Message::Text(texto)) => ao_receber(texto.as_str()),
            Ok(Message::Close(_)) => return Fim::Caiu("o servidor fechou a conexão".into()),
            Ok(_) => {}
            Err(e) if esperou_demais(&e) => {
                // Manda respostas de ping que ficaram pendentes.
                let _ = ws.flush();
            }
            Err(e) => return Fim::Caiu(format!("a conexão caiu: {e}")),
        }
    }
}

/// Dorme um pouco, acordando se pedirem para parar. `false` = pediram para parar.
fn cochilar(tempo: Duration, parar: &AtomicBool) -> bool {
    let fim = Instant::now() + tempo;
    while Instant::now() < fim {
        if parar.load(Ordering::Relaxed) {
            return false;
        }
        thread::sleep(Duration::from_millis(50));
    }
    !parar.load(Ordering::Relaxed)
}
