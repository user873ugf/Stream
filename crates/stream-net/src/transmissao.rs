//! Lado de quem transmite: espera quem quer assistir e manda o vídeo para cada um.

use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use str0m::change::SdpOffer;

use crate::sessao::{
    self, Compartilhado, Entrada, EstadoSessao, Papel, Sessao, Sockets, TAMANHO_DA_FILA, travar,
};
use crate::{ErroRede, MAX_ESPECTADORES, PORTA_PADRAO, Quadro, ip_da_rede_local, sinalizacao};

/// Quantas portas tentar a partir da padrão, se ela estiver ocupada.
const PORTAS: u16 = 10;

/// Uma pessoa assistindo, para mostrar na tela.
#[derive(Debug, Clone)]
pub struct Espectador {
    pub id: u64,
    /// Endereço de onde a pessoa conectou.
    pub endereco: SocketAddr,
    /// A conexão direta e cifrada já abriu.
    pub conectado: bool,
    pub codigo_seguranca: Option<String>,
    pub quadros: u64,
    pub bytes: u64,
}

/// Transmissão aberta: aceita até [`MAX_ESPECTADORES`] pessoas. Fecha tudo ao ser descartada.
pub struct Transmissao {
    porta: u16,
    interno: Arc<Interno>,
    aceitador: Option<JoinHandle<()>>,
}

/// Envia os quadros do encoder para todas as sessões. Pode ser clonado e levado para a
/// thread do encoder.
#[derive(Clone)]
pub struct Emissor(Arc<Interno>);

struct Interno {
    parar: AtomicBool,
    /// Alguém precisa de um quadro-chave; a interface repassa ao encoder.
    pedido_chave: Arc<AtomicBool>,
    proximo_id: AtomicU64,
    sessoes: Mutex<Vec<SessaoAtiva>>,
}

struct SessaoAtiva {
    id: u64,
    endereco: SocketAddr,
    fila: SyncSender<Entrada>,
    perdeu_quadro: Arc<AtomicBool>,
    estado: Compartilhado,
    tcp: TcpStream,
    thread: Option<JoinHandle<()>>,
}

impl SessaoAtiva {
    fn encerrar(&mut self, motivo: &str) {
        let _ = self.fila.try_send(Entrada::Parar(motivo.into()));
        let _ = self.tcp.shutdown(std::net::Shutdown::Both);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }

    fn terminou(&self) -> bool {
        travar(&self.estado).fim.is_some()
    }
}

impl Transmissao {
    /// Abre a porta TCP (a padrão ou uma das seguintes) e começa a aceitar conexões.
    pub fn iniciar() -> Result<Self, ErroRede> {
        let mut ultimo_erro = None;
        let mut ouvinte = None;
        for porta in PORTA_PADRAO..PORTA_PADRAO + PORTAS {
            match TcpListener::bind((Ipv4Addr::UNSPECIFIED, porta)) {
                Ok(l) => {
                    ouvinte = Some(l);
                    break;
                }
                Err(e) => ultimo_erro = Some(e),
            }
        }
        let Some(ouvinte) = ouvinte else {
            return Err(ErroRede(format!(
                "nenhuma porta livre entre {PORTA_PADRAO} e {}: {}",
                PORTA_PADRAO + PORTAS - 1,
                ultimo_erro.map(|e| e.to_string()).unwrap_or_default()
            )));
        };
        let porta = ouvinte.local_addr()?.port();
        ouvinte.set_nonblocking(true)?;

        let interno = Arc::new(Interno {
            parar: AtomicBool::new(false),
            pedido_chave: Arc::new(AtomicBool::new(false)),
            proximo_id: AtomicU64::new(1),
            sessoes: Mutex::new(Vec::new()),
        });
        let interno_thread = Arc::clone(&interno);
        let aceitador = thread::Builder::new()
            .name("transmissao".into())
            .spawn(move || aceitar(ouvinte, interno_thread))?;
        Ok(Self {
            porta,
            interno,
            aceitador: Some(aceitador),
        })
    }

    pub fn porta(&self) -> u16 {
        self.porta
    }

    /// Código para outro PC da rede local (se houver rede).
    pub fn codigo_rede_local(&self) -> Option<String> {
        ip_da_rede_local().map(|ip| format!("{ip}:{}", self.porta))
    }

    /// Código para assistir no mesmo PC.
    pub fn codigo_mesmo_pc(&self) -> String {
        format!("127.0.0.1:{}", self.porta)
    }

    pub fn emissor(&self) -> Emissor {
        Emissor(Arc::clone(&self.interno))
    }

    /// Quem está assistindo agora. Também tira da lista quem já saiu.
    pub fn espectadores(&self) -> Vec<Espectador> {
        let mut sessoes = travar(&self.interno.sessoes);
        sessoes.retain_mut(|s| {
            if s.terminou() {
                s.encerrar("");
                false
            } else {
                true
            }
        });
        sessoes
            .iter()
            .map(|s| {
                let estado = travar(&s.estado).clone();
                Espectador {
                    id: s.id,
                    endereco: s.endereco,
                    conectado: estado.conectada,
                    codigo_seguranca: estado.codigo_seguranca,
                    quadros: estado.quadros,
                    bytes: estado.bytes,
                }
            })
            .collect()
    }

    /// `true` uma vez depois que alguém pediu um quadro-chave (para repassar ao encoder).
    pub fn quadro_chave_pedido(&self) -> bool {
        self.interno.pedido_chave.swap(false, Ordering::Relaxed)
    }
}

impl Drop for Transmissao {
    fn drop(&mut self) {
        self.interno.parar.store(true, Ordering::Relaxed);
        if let Some(t) = self.aceitador.take() {
            let _ = t.join();
        }
        let mut sessoes = std::mem::take(&mut *travar(&self.interno.sessoes));
        for sessao in &mut sessoes {
            sessao.encerrar("a transmissão terminou");
        }
    }
}

impl Emissor {
    /// Entrega o quadro a cada sessão, sem esperar (chamado pela thread do encoder).
    pub fn enviar(&self, quadro: &Quadro) {
        let sessoes = travar(&self.0.sessoes);
        for s in sessoes.iter() {
            sessao::entregar(&s.fila, &s.perdeu_quadro, quadro.clone());
        }
    }

    /// Há alguém conectado (para não gastar tempo copiando quadros à toa).
    pub fn tem_espectadores(&self) -> bool {
        !travar(&self.0.sessoes).is_empty()
    }
}

fn aceitar(ouvinte: TcpListener, interno: Arc<Interno>) {
    while !interno.parar.load(Ordering::Relaxed) {
        match ouvinte.accept() {
            Ok((tcp, endereco)) => {
                let interno = Arc::clone(&interno);
                // Uma thread por conexão: uma negociação lenta não segura as outras.
                let _ = thread::Builder::new()
                    .name("sinalizacao".into())
                    .spawn(move || {
                        let mut tcp = tcp;
                        if let Err(e) = atender(&mut tcp, endereco, &interno) {
                            let _ = sinalizacao::enviar(&mut tcp, "ERRO", &e.0);
                        }
                    });
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(50));
            }
            Err(_) => thread::sleep(Duration::from_millis(200)),
        }
    }
}

/// Negocia a sessão com quem acabou de conectar e, se der certo, começa a enviar o vídeo.
fn atender(
    tcp: &mut TcpStream,
    endereco: SocketAddr,
    interno: &Arc<Interno>,
) -> Result<(), ErroRede> {
    tcp.set_nonblocking(false)?;
    tcp.set_read_timeout(Some(Duration::from_secs(10)))?;
    let _ = tcp.set_nodelay(true);
    let (cabecalho, corpo) = sinalizacao::receber(tcp)?;
    if cabecalho != sinalizacao::VERSAO {
        return Err(ErroRede(
            "versão diferente do Stream (atualize os dois PCs)".into(),
        ));
    }
    let ativas = travar(&interno.sessoes)
        .iter()
        .filter(|s| !s.terminou())
        .count();
    if ativas >= MAX_ESPECTADORES {
        return Err(ErroRede(format!(
            "a transmissão já tem {MAX_ESPECTADORES} pessoas assistindo"
        )));
    }
    let oferta =
        SdpOffer::from_sdp_string(&corpo).map_err(|e| ErroRede(format!("oferta inválida: {e}")))?;

    let mut rtc = sessao::nova_rtc();
    let (fila, recebe) = mpsc::sync_channel(TAMANHO_DA_FILA);
    let sockets = Sockets::abrir(&mut rtc, &fila)?;
    let resposta = rtc
        .sdp_api()
        .accept_offer(oferta)
        .map_err(|e| ErroRede(format!("não deu para aceitar a oferta: {e}")))?;
    sinalizacao::enviar(tcp, "OK", &resposta.to_sdp_string())?;

    let estado = Arc::new(Mutex::new(EstadoSessao::default()));
    let perdeu_quadro = Arc::new(AtomicBool::new(false));
    let papel = Papel::Transmite {
        pedido_chave: Arc::clone(&interno.pedido_chave),
        perdeu_quadro: Arc::clone(&perdeu_quadro),
    };
    let sessao = Sessao::nova(rtc, sockets, papel, Arc::clone(&estado));
    let thread = thread::Builder::new()
        .name("sessao".into())
        .spawn(move || sessao.rodar(recebe))?;

    // Quando a conexão TCP fecha, quem assistia saiu.
    vigiar_tcp(tcp.try_clone()?, fila.clone(), "a pessoa saiu");

    travar(&interno.sessoes).push(SessaoAtiva {
        id: interno.proximo_id.fetch_add(1, Ordering::Relaxed),
        endereco,
        fila,
        perdeu_quadro,
        estado,
        tcp: tcp.try_clone()?,
        thread: Some(thread),
    });
    Ok(())
}

/// Espera a conexão TCP fechar e então encerra a sessão.
pub(crate) fn vigiar_tcp(mut tcp: TcpStream, fila: SyncSender<Entrada>, motivo: &'static str) {
    let _ = thread::Builder::new().name("vigia".into()).spawn(move || {
        let _ = tcp.set_read_timeout(None);
        let mut lixo = [0u8; 64];
        loop {
            match std::io::Read::read(&mut tcp, &mut lixo) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
        }
        let _ = fila.send(Entrada::Parar(motivo.into()));
    });
}
