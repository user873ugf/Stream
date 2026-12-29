//! STUN (RFC 8489): pergunta a um servidor público "de que endereço você me vê?".
//!
//! Em casa, o PC tem um IP da rede local (192.168.x.x) e o roteador troca esse endereço pelo
//! IP público da internet (NAT). O endereço que o servidor STUN vê vira um candidato a mais
//! ("server reflexive") na negociação, e assim dois PCs em casas diferentes conseguem abrir o
//! caminho direto um para o outro. O servidor STUN só vê o seu IP público, nada da conversa.
//!
//! O nome dos servidores vem do DNS do sistema, com prazo curto. Se ele falhar (um DNS próprio
//! que filtra endereços, por exemplo), a consulta vai por HTTPS direto à Cloudflare e ao
//! Google, com o certificado conferido.
//!
//! Não funciona em NAT simétrico (algumas redes de celular e de empresas), em que cada destino
//! recebe uma porta diferente. Perguntar a dois servidores pelo mesmo socket mostra isso.

use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream, ToSocketAddrs, UdpSocket};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::encontro::cripto::aleatorio;
use crate::sessao::travar;

/// Servidores STUN públicos e gratuitos.
pub const SERVIDORES: &[(&str, u16)] = &[
    ("stun.l.google.com", 19302),
    ("stun.cloudflare.com", 3478),
    ("stun1.l.google.com", 19302),
];

const COOKIE: u32 = 0x2112_A442;

/// Quanto esperar a primeira resposta do STUN.
const PRAZO: Duration = Duration::from_millis(900);
/// Depois da primeira resposta, quanto esperar a segunda (para reconhecer o NAT simétrico).
const PRAZO_DA_SEGUNDA: Duration = Duration::from_millis(300);
/// Quanto esperar o DNS do sistema antes de tentar a reserva.
const PRAZO_DO_DNS: Duration = Duration::from_millis(1200);
const PRAZO_DA_RESERVA: Duration = Duration::from_millis(2500);
/// Endereços achados valem por este tempo.
const VALIDADE: Duration = Duration::from_secs(600);

fn pedido(transacao: &[u8; 12]) -> [u8; 20] {
    let mut p = [0u8; 20];
    p[0..2].copy_from_slice(&0x0001u16.to_be_bytes()); // Binding Request
    p[4..8].copy_from_slice(&COOKIE.to_be_bytes());
    p[8..20].copy_from_slice(transacao);
    p
}

/// Lê o endereço de uma resposta de sucesso, se for desta transação.
fn ler_resposta(dados: &[u8], transacao: &[u8; 12]) -> Option<SocketAddr> {
    if dados.len() < 20
        || dados[0..2] != 0x0101u16.to_be_bytes()
        || dados[4..8] != COOKIE.to_be_bytes()
        || &dados[8..20] != transacao
    {
        return None;
    }
    let tamanho = usize::from(u16::from_be_bytes([dados[2], dados[3]]));
    let atributos = dados.get(20..20 + tamanho)?;
    let mut i = 0;
    let mut mapeado = None;
    while i + 4 <= atributos.len() {
        let tipo = u16::from_be_bytes([atributos[i], atributos[i + 1]]);
        let len = usize::from(u16::from_be_bytes([atributos[i + 2], atributos[i + 3]]));
        let valor = atributos.get(i + 4..i + 4 + len)?;
        match tipo {
            // XOR-MAPPED-ADDRESS
            0x0020 => {
                if let Some(endereco) = ler_endereco(valor, Some(transacao)) {
                    return Some(endereco);
                }
            }
            // MAPPED-ADDRESS (servidores antigos)
            0x0001 => mapeado = ler_endereco(valor, None),
            _ => {}
        }
        i += 4 + len.div_ceil(4) * 4;
    }
    mapeado
}

/// Endereço de um atributo; com `transacao`, desfaz o XOR.
fn ler_endereco(valor: &[u8], transacao: Option<&[u8; 12]>) -> Option<SocketAddr> {
    let familia = *valor.get(1)?;
    let mut porta = u16::from_be_bytes([*valor.get(2)?, *valor.get(3)?]);
    let mut mascara = [0u8; 16];
    if let Some(transacao) = transacao {
        porta ^= (COOKIE >> 16) as u16;
        mascara[..4].copy_from_slice(&COOKIE.to_be_bytes());
        mascara[4..].copy_from_slice(transacao);
    }
    let ip = match familia {
        0x01 => {
            let mut b: [u8; 4] = valor.get(4..8)?.try_into().ok()?;
            b.iter_mut().zip(mascara).for_each(|(b, m)| *b ^= m);
            IpAddr::V4(Ipv4Addr::from(b))
        }
        0x02 => {
            let mut b: [u8; 16] = valor.get(4..20)?.try_into().ok()?;
            b.iter_mut().zip(mascara).for_each(|(b, m)| *b ^= m);
            IpAddr::V6(Ipv6Addr::from(b))
        }
        _ => return None,
    };
    (!ip.is_unspecified()).then(|| SocketAddr::new(ip, porta))
}

/// Endereços dos servidores STUN e como foram achados.
#[derive(Debug, Clone, Default)]
pub struct Servidores {
    pub enderecos: Vec<SocketAddr>,
    /// O DNS do sistema falhou e a reserva resolveu.
    pub pela_reserva: bool,
}

/// Acha os servidores STUN. Pode demorar uns segundos se o DNS falhar: chame fora das threads
/// que atendem a sala ou a tela. O resultado bom fica guardado por alguns minutos.
pub fn resolver_servidores() -> Servidores {
    static GUARDADO: Mutex<Option<(Instant, Servidores)>> = Mutex::new(None);
    if let Some((quando, servidores)) = &*travar(&GUARDADO)
        && quando.elapsed() < VALIDADE
    {
        return servidores.clone();
    }
    let mut servidores = Servidores {
        enderecos: em_paralelo(PRAZO_DO_DNS, |nome, porta| {
            (nome, porta)
                .to_socket_addrs()
                .map(|e| e.collect())
                .unwrap_or_default()
        }),
        pela_reserva: false,
    };
    // Um DNS que filtra costuma responder 0.0.0.0 ou um endereço da própria rede.
    servidores.enderecos.retain(|e| publico(&e.ip()));
    if servidores.enderecos.is_empty() {
        servidores.enderecos = em_paralelo(PRAZO_DA_RESERVA, dns_por_https);
        servidores.enderecos.retain(|e| publico(&e.ip()));
        servidores.pela_reserva = !servidores.enderecos.is_empty();
    }
    if !servidores.enderecos.is_empty() {
        *travar(&GUARDADO) = Some((Instant::now(), servidores.clone()));
    }
    servidores
}

/// Endereço que pode ser de um servidor na internet.
pub fn publico(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, ..] = ip.octets();
            !(ip.is_private()
                || ip.is_loopback()
                || ip.is_link_local()
                || ip.is_unspecified()
                || ip.is_broadcast()
                || ip.is_documentation()
                || ip.is_multicast()
                // CGNAT, que também é a faixa do Tailscale.
                || (a == 100 && (64..128).contains(&b)))
        }
        IpAddr::V6(ip) => {
            !(ip.is_loopback()
                || ip.is_unspecified()
                || ip.is_unique_local()
                || ip.is_unicast_link_local()
                || ip.is_multicast())
        }
    }
}

/// Consulta todos os servidores ao mesmo tempo, sem passar do prazo: a consulta do sistema não
/// tem prazo próprio, e a que atrasar termina sozinha numa thread esquecida.
fn em_paralelo(prazo: Duration, consulta: fn(&str, u16) -> Vec<SocketAddr>) -> Vec<SocketAddr> {
    let (manda, recebe) = mpsc::channel();
    for (i, &(nome, porta)) in SERVIDORES.iter().enumerate() {
        let manda = manda.clone();
        let _ = std::thread::Builder::new()
            .name("dns".into())
            .spawn(move || {
                let _ = manda.send((i, consulta(nome, porta)));
            });
    }
    drop(manda);
    let fim = Instant::now() + prazo;
    let mut respostas = Vec::new();
    while let Ok(r) = recebe.recv_timeout(fim.saturating_duration_since(Instant::now())) {
        respostas.push(r);
    }
    respostas.sort_by_key(|(i, _)| *i);
    // Um endereço de cada família por servidor.
    let mut enderecos: Vec<SocketAddr> = Vec::new();
    for (_, achados) in respostas {
        let v4 = achados.iter().find(|e| e.is_ipv4());
        let v6 = achados.iter().find(|e| e.is_ipv6());
        for e in [v4, v6].into_iter().flatten() {
            if !enderecos.contains(e) {
                enderecos.push(*e);
            }
        }
    }
    enderecos
}

/// Pergunta o endereço por HTTPS a serviços de DNS conhecidos pelo próprio IP (o certificado
/// deles vale para o IP), sem passar pelo DNS do PC.
fn dns_por_https(nome: &str, porta: u16) -> Vec<SocketAddr> {
    let servicos = [
        (Ipv4Addr::new(1, 1, 1, 1), "/dns-query"),
        (Ipv4Addr::new(8, 8, 8, 8), "/resolve"),
    ];
    for (ip, caminho) in servicos {
        let mut achados = Vec::new();
        for tipo in ["A", "AAAA"] {
            if let Some(corpo) = buscar(ip, &format!("{caminho}?name={nome}&type={tipo}")) {
                achados.extend(ler_dns_json(&corpo));
            }
        }
        if !achados.is_empty() {
            return achados
                .into_iter()
                .map(|ip| SocketAddr::new(ip, porta))
                .collect();
        }
    }
    Vec::new()
}

/// Os endereços de uma resposta `application/dns-json`.
fn ler_dns_json(corpo: &str) -> Vec<IpAddr> {
    #[derive(serde::Deserialize)]
    struct Resposta {
        #[serde(rename = "Answer", default)]
        respostas: Vec<Registro>,
    }
    #[derive(serde::Deserialize)]
    struct Registro {
        data: String,
    }
    serde_json::from_str::<Resposta>(corpo)
        .map(|r| {
            r.respostas
                .iter()
                .filter_map(|r| r.data.parse().ok())
                .collect()
        })
        .unwrap_or_default()
}

/// Um GET por HTTPS, pequeno e com prazo.
fn buscar(ip: Ipv4Addr, caminho: &str) -> Option<String> {
    const PRAZO: Duration = Duration::from_millis(1000);
    let raizes = rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    let provedor = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provedor)
        .with_safe_default_protocol_versions()
        .ok()?
        .with_root_certificates(raizes)
        .with_no_client_auth();
    let nome = rustls::pki_types::ServerName::IpAddress(IpAddr::V4(ip).into());
    let tls = rustls::ClientConnection::new(Arc::new(config), nome).ok()?;
    let tcp = TcpStream::connect_timeout(&SocketAddr::new(IpAddr::V4(ip), 443), PRAZO).ok()?;
    tcp.set_read_timeout(Some(PRAZO)).ok()?;
    tcp.set_write_timeout(Some(PRAZO)).ok()?;
    let mut fluxo = rustls::StreamOwned::new(tls, tcp);
    // HTTP/1.0: a resposta vem inteira, sem pedaços, e a conexão fecha no fim.
    write!(
        fluxo,
        "GET {caminho} HTTP/1.0\r\nHost: {ip}\r\nAccept: application/dns-json\r\n\r\n"
    )
    .ok()?;
    let mut dados = Vec::new();
    // Um servidor que fecha sem avisar dá erro no fim, com os dados já lidos.
    let _ = fluxo.take(16 * 1024).read_to_end(&mut dados);
    let texto = String::from_utf8(dados).ok()?;
    let (cabecalho, corpo) = texto.split_once("\r\n\r\n")?;
    cabecalho
        .lines()
        .next()?
        .contains(" 200")
        .then(|| corpo.to_string())
}

/// O que o STUN contou sobre um socket.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Publico {
    pub endereco: Option<SocketAddr>,
    /// Dois servidores viram portas diferentes.
    pub simetrico: bool,
}

/// Endereço público do socket visto de fora, se algum servidor responder a tempo. Usa o prazo
/// de leitura do próprio socket (curto) para não travar.
pub fn endereco_publico(socket: &UdpSocket, servidores: &[SocketAddr]) -> Publico {
    let mut achado = Publico::default();
    let Ok(local) = socket.local_addr() else {
        return achado;
    };
    let servidores: Vec<&SocketAddr> = servidores
        .iter()
        .filter(|s| s.is_ipv4() == local.is_ipv4())
        .collect();
    if servidores.is_empty() {
        return achado;
    }
    let transacao: [u8; 12] = aleatorio();
    let pedido = pedido(&transacao);
    let enviar = || {
        servidores
            .iter()
            .filter(|s| socket.send_to(&pedido, s).is_ok())
            .count()
    };
    if enviar() == 0 {
        return achado;
    }
    let inicio = Instant::now();
    let mut fim = inicio + PRAZO;
    let mut repetido = false;
    let mut buffer = [0u8; 576];
    let mut vistos: Vec<SocketAddr> = Vec::new();
    while Instant::now() < fim {
        match socket.recv_from(&mut buffer) {
            Ok((n, origem)) if servidores.contains(&&origem) && !vistos.contains(&origem) => {
                let Some(endereco) = ler_resposta(&buffer[..n], &transacao) else {
                    continue;
                };
                vistos.push(origem);
                match achado.endereco {
                    None => {
                        achado.endereco = Some(endereco);
                        fim = fim.min(Instant::now() + PRAZO_DA_SEGUNDA);
                        if servidores.len() == 1 {
                            break;
                        }
                    }
                    Some(primeiro) => {
                        achado.simetrico = primeiro != endereco;
                        break;
                    }
                }
            }
            _ => {
                // Um pacote perdido não pode custar a conexão: pergunta mais uma vez.
                if !repetido && vistos.is_empty() && inicio.elapsed() > PRAZO / 3 {
                    repetido = true;
                    enviar();
                }
            }
        }
    }
    achado
}

#[cfg(test)]
mod testes {
    use super::*;

    fn resposta(transacao: &[u8; 12], endereco: SocketAddr) -> Vec<u8> {
        let mut mascara = COOKIE.to_be_bytes().to_vec();
        mascara.extend_from_slice(transacao);
        let ip: Vec<u8> = match endereco.ip() {
            IpAddr::V4(ip) => ip.octets().to_vec(),
            IpAddr::V6(ip) => ip.octets().to_vec(),
        };
        let mut r = vec![0x01, 0x01, 0, (8 + ip.len()) as u8];
        r.extend_from_slice(&COOKIE.to_be_bytes());
        r.extend_from_slice(transacao);
        r.extend_from_slice(&[0x00, 0x20, 0, (4 + ip.len()) as u8, 0]);
        r.push(if endereco.is_ipv4() { 1 } else { 2 });
        r.extend_from_slice(&(endereco.port() ^ 0x2112).to_be_bytes());
        r.extend(ip.iter().zip(&mascara).map(|(a, b)| a ^ b));
        r
    }

    #[test]
    fn le_xor_mapped_address_em_ipv4_e_ipv6() {
        let transacao = [5u8; 12];
        for texto in ["203.0.113.7:54321", "[2001:db8::7]:40000"] {
            let endereco: SocketAddr = texto.parse().unwrap();
            let r = resposta(&transacao, endereco);
            assert_eq!(ler_resposta(&r, &transacao), Some(endereco));
            assert_eq!(ler_resposta(&r, &[6u8; 12]), None);
            // Cortada em qualquer ponto: não lê nem quebra.
            for n in 0..r.len() {
                assert_eq!(ler_resposta(&r[..n], &transacao), None);
            }
        }
    }

    /// Servidor STUN de mentira que responde sempre a mesma porta pública.
    fn servidor(porta_publica: u16) -> SocketAddr {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        let endereco = socket.local_addr().unwrap();
        std::thread::spawn(move || {
            let mut b = [0u8; 100];
            while let Ok((n, de)) = socket.recv_from(&mut b) {
                let transacao: [u8; 12] = b[8..n].try_into().unwrap();
                let publico = SocketAddr::from(([203, 0, 113, 7], porta_publica));
                let _ = socket.send_to(&resposta(&transacao, publico), de);
            }
        });
        endereco
    }

    #[test]
    fn dois_servidores_revelam_o_nat_simetrico() {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        socket
            .set_read_timeout(Some(Duration::from_millis(50)))
            .unwrap();
        let normal = endereco_publico(&socket, &[servidor(5000), servidor(5000)]);
        assert_eq!(normal.endereco.unwrap().port(), 5000);
        assert!(!normal.simetrico);
        assert!(endereco_publico(&socket, &[servidor(5000), servidor(5001)]).simetrico);
        let mudo = UdpSocket::bind("127.0.0.1:0").unwrap();
        let ninguem = endereco_publico(&socket, &[mudo.local_addr().unwrap()]);
        assert_eq!(ninguem, Publico::default());
    }

    #[test]
    fn le_a_resposta_do_dns_por_https() {
        let corpo = r#"{"Status":0,"Answer":[{"name":"a","type":5,"data":"b."},
            {"name":"b","type":1,"data":"203.0.113.9"}]}"#;
        assert_eq!(
            ler_dns_json(corpo),
            vec!["203.0.113.9".parse::<IpAddr>().unwrap()]
        );
        assert!(ler_dns_json("não é json").is_empty());
    }

    #[test]
    fn endereco_publico_de_verdade() {
        for ip in [
            "0.0.0.0",
            "192.168.1.1",
            "100.100.1.1",
            "127.0.0.1",
            "fd00::1",
        ] {
            assert!(!publico(&ip.parse().unwrap()), "{ip}");
        }
        assert!(publico(&"1.1.1.1".parse().unwrap()));
    }
}
