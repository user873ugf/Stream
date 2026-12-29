//! Servidor de encontro do Stream (`stream-signal`).
//!
//! Faz uma coisa só: quem entra numa **sala** recebe as mensagens que os outros da mesma sala
//! mandam. As mensagens já chegam cifradas pelo app com a chave do código de convite; o
//! servidor não tem essa chave, então não lê nada, não sabe quem é quem e não consegue forjar
//! ou trocar mensagens (o app joga fora o que não abre com a chave). Nada fica guardado: a sala
//! some quando o último sai. O vídeo nunca passa por aqui.
//!
//! O protocolo (JSON por WebSocket) está em `PROTOCOLO.md`, para quem quiser escrever o seu.

use std::collections::HashMap;
use std::io::{self, ErrorKind, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tungstenite::protocol::WebSocketConfig;
use tungstenite::{Message, WebSocket};

/// Porta padrão.
pub const PORTA_PADRAO: u16 = 47900;

/// Limites contra abuso.
pub const MAX_CONEXOES: usize = 2000;
/// Conexões ao mesmo tempo vindas de um mesmo endereço da internet (uma casa inteira costuma
/// ter um só). Endereços da rede local não contam: atrás de um proxy, todos chegam por ele.
pub const MAX_POR_ENDERECO: usize = 32;
pub const MAX_SALAS: usize = 20_000;
pub const MAX_POR_SALA: usize = 8;
/// Maior mensagem aceita (um SDP cifrado tem poucos kB).
pub const MAX_MENSAGEM: usize = 64 * 1024;
/// Mensagens por conexão a cada 10 segundos.
pub const MAX_POR_JANELA: u32 = 60;
/// Conexão sem nenhum sinal por este tempo é fechada.
pub const OCIOSA: Duration = Duration::from_secs(120);

/// Tempo total para a conexão virar WebSocket.
pub const PRAZO_DE_ENTRADA: Duration = Duration::from_secs(10);

/// Memória da pilha de cada conexão: o trabalho é pequeno e podem ser muitas.
const PILHA: usize = 256 * 1024;
const FILA_POR_CONEXAO: usize = 64;

/// Servidor rodando em segundo plano (usado nos testes e por quem embute o servidor).
pub struct Servidor {
    endereco: SocketAddr,
    parar: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Servidor {
    /// Abre a porta e começa a atender. Use `127.0.0.1:0` para uma porta livre qualquer.
    pub fn iniciar(endereco: &str) -> std::io::Result<Self> {
        Self::iniciar_com(endereco, Limites::default())
    }

    pub fn iniciar_com(endereco: &str, limites: Limites) -> std::io::Result<Self> {
        let ouvinte = TcpListener::bind(endereco)?;
        let endereco = ouvinte.local_addr()?;
        let parar = Arc::new(AtomicBool::new(false));
        let parar_t = Arc::clone(&parar);
        let thread = thread::Builder::new()
            .name("stream-signal".into())
            .spawn(move || servir_com(ouvinte, &parar_t, limites))?;
        Ok(Self {
            endereco,
            parar,
            thread: Some(thread),
        })
    }

    pub fn endereco(&self) -> SocketAddr {
        self.endereco
    }
}

impl Drop for Servidor {
    fn drop(&mut self) {
        self.parar.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// O que muda de um servidor para outro.
#[derive(Clone, Copy, Debug)]
pub struct Limites {
    /// Conexões por endereço da internet; 0 = sem limite.
    pub por_endereco: usize,
    pub prazo_de_entrada: Duration,
    /// Conta também os endereços da rede local e do próprio PC.
    pub contar_locais: bool,
}

impl Default for Limites {
    fn default() -> Self {
        Self {
            por_endereco: MAX_POR_ENDERECO,
            prazo_de_entrada: PRAZO_DE_ENTRADA,
            contar_locais: false,
        }
    }
}

struct Membro {
    id: u64,
    saida: SyncSender<String>,
}

#[derive(Default)]
struct Estado {
    /// Conexões abertas por endereço. Só em memória, e some quando a última fecha.
    enderecos: Mutex<HashMap<IpAddr, usize>>,
    salas: Mutex<HashMap<String, Vec<Membro>>>,
    conexoes: AtomicUsize,
    proximo_id: AtomicU64,
}

fn travar<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// O endereço que vale para o limite, ou nada quando ele não conta. No IPv6, uma casa recebe
/// uma faixa /64 inteira, então vale a faixa.
fn endereco_contado(ip: IpAddr, limites: &Limites) -> Option<IpAddr> {
    let ip = ip.to_canonical();
    let local = match ip {
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_private() || v4.is_link_local(),
        IpAddr::V6(v6) => v6.is_loopback() || v6.is_unique_local() || v6.is_unicast_link_local(),
    };
    if limites.por_endereco == 0 || (local && !limites.contar_locais) {
        return None;
    }
    Some(match ip {
        IpAddr::V4(_) => ip,
        IpAddr::V6(v6) => {
            let mut partes = v6.segments();
            partes[4..].fill(0);
            IpAddr::from(partes)
        }
    })
}

/// Lugar ocupado por uma conexão; devolvido ao sair, mesmo se a thread cair.
struct Lugar {
    estado: Arc<Estado>,
    endereco: Option<IpAddr>,
}

impl Lugar {
    fn ocupar(estado: &Arc<Estado>, ip: IpAddr, limites: &Limites) -> Option<Self> {
        if estado.conexoes.load(Ordering::Relaxed) >= MAX_CONEXOES {
            return None;
        }
        let endereco = endereco_contado(ip, limites);
        if let Some(e) = endereco {
            let mut enderecos = travar(&estado.enderecos);
            let abertas = enderecos.entry(e).or_default();
            if *abertas >= limites.por_endereco {
                return None;
            }
            *abertas += 1;
        }
        estado.conexoes.fetch_add(1, Ordering::Relaxed);
        Some(Self {
            estado: Arc::clone(estado),
            endereco,
        })
    }
}

impl Drop for Lugar {
    fn drop(&mut self) {
        self.estado.conexoes.fetch_sub(1, Ordering::Relaxed);
        if let Some(e) = self.endereco {
            let mut enderecos = travar(&self.estado.enderecos);
            if let Some(abertas) = enderecos.get_mut(&e) {
                *abertas -= 1;
                if *abertas == 0 {
                    enderecos.remove(&e);
                }
            }
        }
    }
}

/// Atende conexões até `parar`, com os limites padrão.
pub fn servir(ouvinte: TcpListener, parar: &AtomicBool) {
    servir_com(ouvinte, parar, Limites::default());
}

/// Atende conexões até `parar`.
pub fn servir_com(ouvinte: TcpListener, parar: &AtomicBool, limites: Limites) {
    let estado = Arc::new(Estado::default());
    let _ = ouvinte.set_nonblocking(true);
    while !parar.load(Ordering::Relaxed) {
        match ouvinte.accept() {
            Ok((tcp, de)) => {
                let Some(lugar) = Lugar::ocupar(&estado, de.ip(), &limites) else {
                    continue; // fecha ao descartar
                };
                // Se a thread não abrir, o lugar volta junto com o que ela levaria.
                let _ = thread::Builder::new()
                    .name("conexao".into())
                    .stack_size(PILHA)
                    .spawn(move || atender(tcp, &lugar.estado, limites.prazo_de_entrada));
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => thread::sleep(Duration::from_millis(20)),
            Err(_) => thread::sleep(Duration::from_millis(100)),
        }
    }
}

/// Socket em que cada etapa de leitura tem hora para acabar, contando todos os pedaços que
/// chegam (o prazo do sistema recomeça a cada pedaço).
struct ComPrazo {
    tcp: TcpStream,
    ate: Instant,
}

impl ComPrazo {
    fn ler_ate(&mut self, prazo: Duration) {
        self.ate = Instant::now() + prazo;
    }
}

impl Read for ComPrazo {
    fn read(&mut self, destino: &mut [u8]) -> io::Result<usize> {
        let falta = self.ate.saturating_duration_since(Instant::now());
        if falta.is_zero() {
            return Err(ErrorKind::WouldBlock.into());
        }
        // Menos de 1 ms pode virar "sem prazo" em alguns sistemas.
        self.tcp
            .set_read_timeout(Some(falta.max(Duration::from_millis(1))))?;
        self.tcp.read(destino)
    }
}

impl Write for ComPrazo {
    fn write(&mut self, dados: &[u8]) -> io::Result<usize> {
        self.tcp.write(dados)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.tcp.flush()
    }
}

fn configuracao() -> WebSocketConfig {
    WebSocketConfig::default()
        .max_message_size(Some(MAX_MENSAGEM * 2))
        .max_frame_size(Some(MAX_MENSAGEM * 2))
}

fn atender(tcp: TcpStream, estado: &Estado, prazo_de_entrada: Duration) {
    let _ = tcp.set_nonblocking(false);
    let _ = tcp.set_nodelay(true);
    let _ = tcp.set_write_timeout(Some(Duration::from_secs(10)));
    let socket = ComPrazo {
        tcp,
        ate: Instant::now() + prazo_de_entrada,
    };
    let Ok(mut ws) = tungstenite::accept_with_config(socket, Some(configuracao())) else {
        return;
    };
    let (saida, fila) = mpsc::sync_channel(FILA_POR_CONEXAO);
    let mut conexao = Conexao {
        id: estado.proximo_id.fetch_add(1, Ordering::Relaxed),
        sala: None,
        saida,
        janela: (Instant::now(), 0),
    };
    conexao.laco(&mut ws, &fila, estado);
    conexao.sair(estado);
    let _ = ws.close(None);
    let _ = ws.flush();
}

struct Conexao {
    id: u64,
    sala: Option<String>,
    saida: SyncSender<String>,
    /// Início da janela de 10 s e mensagens nela.
    janela: (Instant, u32),
}

impl Conexao {
    fn laco(&mut self, ws: &mut WebSocket<ComPrazo>, fila: &Receiver<String>, estado: &Estado) {
        let mut ultimo_sinal = Instant::now();
        loop {
            loop {
                match fila.try_recv() {
                    Ok(texto) => {
                        if ws.send(Message::text(texto)).is_err() {
                            return;
                        }
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => return,
                }
            }
            if ultimo_sinal.elapsed() > OCIOSA {
                return;
            }
            ws.get_mut().ler_ate(Duration::from_millis(50));
            match ws.read() {
                Ok(Message::Text(texto)) => {
                    ultimo_sinal = Instant::now();
                    if let Some(resposta) = self.tratar(texto.as_str(), estado)
                        && ws.send(Message::text(resposta)).is_err()
                    {
                        return;
                    }
                }
                Ok(Message::Close(_)) => return,
                Ok(_) => ultimo_sinal = Instant::now(),
                Err(tungstenite::Error::Io(e))
                    if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
                {
                    let _ = ws.flush();
                }
                Err(_) => return,
            }
        }
    }

    /// Trata uma mensagem do cliente; devolve a resposta direta, se houver.
    fn tratar(&mut self, texto: &str, estado: &Estado) -> Option<String> {
        let erro = |motivo: &str| Some(json!({"tipo": "erro", "motivo": motivo}).to_string());
        if !self.dentro_do_limite() {
            return erro("mensagens demais; espere um pouco");
        }
        let Ok(valor) = serde_json::from_str::<Value>(texto) else {
            return erro("JSON inválido");
        };
        match valor["tipo"].as_str() {
            Some("entrar") => {
                let Some(sala) = valor["sala"].as_str().filter(|s| sala_valida(s)) else {
                    return erro("sala inválida (16 a 128 caracteres hexadecimais)");
                };
                match self.entrar(sala, estado) {
                    Ok(()) => Some(json!({"tipo": "ok"}).to_string()),
                    Err(motivo) => erro(motivo),
                }
            }
            Some("enviar") => {
                let Some(sala) = &self.sala else {
                    return erro("entre numa sala antes de enviar");
                };
                let Some(dados) = valor["dados"].as_str().filter(|d| dados_validos(d)) else {
                    return erro("dados inválidos (base64, até 64 kB)");
                };
                let mensagem = json!({"tipo": "mensagem", "dados": dados}).to_string();
                let salas = travar(&estado.salas);
                for membro in salas.get(sala).into_iter().flatten() {
                    if membro.id != self.id {
                        // Quem não dá conta de ler perde a mensagem; o app repete o que importa.
                        match membro.saida.try_send(mensagem.clone()) {
                            Ok(()) | Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => {
                            }
                        }
                    }
                }
                None
            }
            Some("sair") => {
                self.sair(estado);
                Some(json!({"tipo": "ok"}).to_string())
            }
            _ => erro("tipo desconhecido"),
        }
    }

    fn dentro_do_limite(&mut self) -> bool {
        let (inicio, contagem) = &mut self.janela;
        if inicio.elapsed() > Duration::from_secs(10) {
            *inicio = Instant::now();
            *contagem = 0;
        }
        *contagem += 1;
        *contagem <= MAX_POR_JANELA
    }

    fn entrar(&mut self, sala: &str, estado: &Estado) -> Result<(), &'static str> {
        self.sair(estado);
        let mut salas = travar(&estado.salas);
        if !salas.contains_key(sala) && salas.len() >= MAX_SALAS {
            return Err("servidor cheio; tente mais tarde");
        }
        let membros = salas.entry(sala.to_string()).or_default();
        if membros.len() >= MAX_POR_SALA {
            return Err("sala cheia");
        }
        membros.push(Membro {
            id: self.id,
            saida: self.saida.clone(),
        });
        self.sala = Some(sala.to_string());
        Ok(())
    }

    fn sair(&mut self, estado: &Estado) {
        let Some(sala) = self.sala.take() else {
            return;
        };
        let mut salas = travar(&estado.salas);
        if let Some(membros) = salas.get_mut(&sala) {
            membros.retain(|m| m.id != self.id);
            if membros.is_empty() {
                salas.remove(&sala);
            }
        }
    }
}

fn sala_valida(sala: &str) -> bool {
    (16..=128).contains(&sala.len()) && sala.bytes().all(|b| b.is_ascii_hexdigit())
}

fn dados_validos(dados: &str) -> bool {
    !dados.is_empty()
        && dados.len() <= MAX_MENSAGEM
        && dados
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
}

#[cfg(test)]
mod testes {
    use super::*;
    use std::net::TcpStream;

    type Cliente = WebSocket<tungstenite::stream::MaybeTlsStream<TcpStream>>;

    fn cliente(servidor: &Servidor) -> Cliente {
        let (ws, _) = tungstenite::connect(format!("ws://{}", servidor.endereco())).unwrap();
        ws
    }

    fn mandar(ws: &mut Cliente, valor: Value) {
        ws.send(Message::text(valor.to_string())).unwrap();
    }

    fn ler(ws: &mut Cliente) -> Value {
        loop {
            if let Message::Text(t) = ws.read().unwrap() {
                return serde_json::from_str(t.as_str()).unwrap();
            }
        }
    }

    #[test]
    fn repassa_so_para_os_outros_da_sala() {
        let servidor = Servidor::iniciar("127.0.0.1:0").unwrap();
        let sala = "ab".repeat(32);
        let (mut a, mut b, mut c) = (cliente(&servidor), cliente(&servidor), cliente(&servidor));
        for (ws, s) in [(&mut a, &sala), (&mut b, &sala), (&mut c, &"cd".repeat(32))] {
            mandar(ws, json!({"tipo": "entrar", "sala": s}));
            assert_eq!(ler(ws)["tipo"], "ok");
        }
        mandar(&mut a, json!({"tipo": "enviar", "dados": "b2k="}));
        let recebido = ler(&mut b);
        assert_eq!(recebido, json!({"tipo": "mensagem", "dados": "b2k="}));
        // C está em outra sala; A não recebe de volta a própria mensagem.
        mandar(&mut b, json!({"tipo": "enviar", "dados": "dGNoYXU="}));
        assert_eq!(ler(&mut a)["dados"], "dGNoYXU=");
        mandar(&mut c, json!({"tipo": "enviar", "dados": "eA=="}));
        mandar(&mut a, json!({"tipo": "enviar", "dados": "eQ=="}));
        assert_eq!(ler(&mut b)["dados"], "eQ==");
    }

    #[test]
    fn recusa_o_que_nao_segue_o_protocolo() {
        let servidor = Servidor::iniciar("127.0.0.1:0").unwrap();
        let mut a = cliente(&servidor);
        mandar(&mut a, json!({"tipo": "enviar", "dados": "eA=="}));
        assert_eq!(ler(&mut a)["tipo"], "erro");
        mandar(&mut a, json!({"tipo": "entrar", "sala": "não é hex"}));
        assert_eq!(ler(&mut a)["tipo"], "erro");
        mandar(&mut a, json!({"tipo": "entrar", "sala": "ab".repeat(32)}));
        assert_eq!(ler(&mut a)["tipo"], "ok");
        mandar(&mut a, json!({"tipo": "enviar", "dados": "<script>"}));
        assert_eq!(ler(&mut a)["tipo"], "erro");
    }

    #[test]
    fn sala_tem_limite() {
        let servidor = Servidor::iniciar("127.0.0.1:0").unwrap();
        let sala = "ef".repeat(32);
        let mut clientes = Vec::new();
        for _ in 0..MAX_POR_SALA {
            let mut ws = cliente(&servidor);
            mandar(&mut ws, json!({"tipo": "entrar", "sala": sala}));
            assert_eq!(ler(&mut ws)["tipo"], "ok");
            clientes.push(ws);
        }
        let mut mais_um = cliente(&servidor);
        mandar(&mut mais_um, json!({"tipo": "entrar", "sala": sala}));
        assert_eq!(ler(&mut mais_um)["motivo"], "sala cheia");
    }

    #[test]
    fn cada_endereco_tem_um_limite_de_conexoes() {
        let limites = Limites {
            por_endereco: 2,
            contar_locais: true,
            ..Limites::default()
        };
        let servidor = Servidor::iniciar_com("127.0.0.1:0", limites).unwrap();
        let endereco = format!("ws://{}", servidor.endereco());
        let primeiro = cliente(&servidor);
        let _segundo = cliente(&servidor);
        assert!(tungstenite::connect(&endereco).is_err());
        // Quando um sai, o lugar volta.
        drop(primeiro);
        let inicio = Instant::now();
        while tungstenite::connect(&endereco).is_err() {
            assert!(inicio.elapsed() < Duration::from_secs(5));
            thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    fn rede_local_nao_conta_e_ipv6_conta_por_faixa() {
        let l = Limites::default();
        let ip = |t: &str| t.parse::<IpAddr>().unwrap();
        for local in [
            "127.0.0.1",
            "10.1.2.3",
            "::ffff:192.168.0.2",
            "::1",
            "fd00::1",
        ] {
            assert_eq!(endereco_contado(ip(local), &l), None, "{local}");
        }
        assert_eq!(
            endereco_contado(ip("203.0.113.5"), &l),
            Some(ip("203.0.113.5"))
        );
        assert_eq!(
            endereco_contado(ip("2001:db8:1:2:3:4:5:6"), &l),
            Some(ip("2001:db8:1:2::"))
        );
    }

    #[test]
    fn entrada_tem_prazo_total() {
        let limites = Limites {
            prazo_de_entrada: Duration::from_millis(400),
            ..Limites::default()
        };
        let servidor = Servidor::iniciar_com("127.0.0.1:0", limites).unwrap();
        let mut tcp = TcpStream::connect(servidor.endereco()).unwrap();
        tcp.set_read_timeout(Some(Duration::from_millis(100)))
            .unwrap();
        let inicio = Instant::now();
        // Manda aos poucos, sem nunca terminar: o servidor tem que fechar mesmo assim.
        loop {
            assert!(inicio.elapsed() < Duration::from_secs(5), "não fechou");
            if tcp.write_all(b"G").is_err() {
                break;
            }
            match tcp.read(&mut [0; 16]) {
                Ok(0) => break,
                Err(e) if !matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => break,
                _ => {}
            }
        }
        assert!(inicio.elapsed() >= Duration::from_millis(300));
    }
}
